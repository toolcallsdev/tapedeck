import AVKit
import MediaPlayer
import SwiftUI
import TapeDeckKit

/// The full-screen player the mini player opens, laid out as Apple Music's: a grab handle (drag the top down to close),
/// the big cover, title and artist with a heart and "more", the seek rail, the transport, and a bottom row of Lyrics,
/// the sleep timer and Up next. Lyrics or Up next shrink the cover into a header row and fill the middle; the controls
/// stay where they are. The window is tinted from the cover, as on the Mac.
struct NowPlayingPage: View {
    typealias Now = NowPlayingModel.Now

    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    @Environment(\.dismiss) private var dismiss
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var model = NowPlayingModel.shared
    /// Where the seek rail is dragged to, until the finger lifts (the Mac's `seek_drag`).
    @State private var seekDrag: Double?
    /// How far the top of the page is pulled down; past `closeAt` it closes.
    @State private var pull: CGFloat = 0
    /// The artist or album page opened from the line under the title, shown over the player.
    @State private var opened: OpenedPage?
    @Namespace private var art

    private static let closeAt: CGFloat = 120

    var body: some View {
        let now = model.now(session: session, player: player)
        VStack(spacing: 0) {
            VStack(spacing: 0) {
                grabber
                if model.tab == .cover {
                    bigCover(now).padding(.top, Th.s24)
                } else {
                    miniHeader(now).padding(.top, Th.s8)
                }
            }
            .contentShape(Rectangle())
            .gesture(closeDrag)
            if model.tab == .cover {
                // The title sits a fixed step under the cover; what the screen has left goes above the controls.
                meta(now).padding(.top, Th.s24)
                Spacer(minLength: Th.s16)
            } else {
                middle(now)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
                    .padding(.top, Th.s16)
            }
            SeekBar(position: now.time, duration: now.duration, drag: $seekDrag) { player.seek(to: $0) }
                .allowsHitTesting(now.track != nil)
                .padding(.top, Th.s12)
            times(now).padding(.top, Th.s4)
            transport(now).padding(.top, Th.s12)
            volume.padding(.top, Th.s12)
            bottomRow(now).padding(.top, Th.s16).padding(.bottom, Th.s8)
        }
        .padding(.horizontal, Th.npInset390)
        .animation(reduceMotion ? nil : .spring(response: 0.42, dampingFraction: 0.86), value: model.tab)
        .animation(reduceMotion ? nil : .spring(response: 0.5, dampingFraction: 0.7), value: now.isPlaying)
        .background {
            // The cover's tint runs the whole height, as Apple Music's player does, fading to a third at the bottom.
            ZStack {
                Th.base
                LinearGradient(colors: [model.tint.a, model.tint.a.opacity(Th.npWashFloor)], startPoint: .top, endPoint: .bottom)
            }
            .ignoresSafeArea()
        }
        .offset(y: pull)
        .task(id: now.track?.videoId) { model.show(now.track, session: session, player: player) }
        .sheet(item: $opened) { opened in
            NavigationStack { BrowsePage(page: opened.page) }
                .environment(session).environment(player)
        }
        .playlistActions()
        .overlay {
            // Above the seek rail: here there is no capsule, but the controls fill the bottom of the screen.
            Color.clear.libraryToast(player.noticeBinding).padding(.bottom, Th.npToastLift).allowsHitTesting(false)
        }
        .accessibilityAction(.escape) { dismiss() }
    }

    // MARK: Top

    private var grabber: some View {
        Button { dismiss() } label: {
            Capsule().fill(Th.text3).frame(width: Th.npGrabberW, height: Th.npGrabberH)
                .frame(maxWidth: .infinity, minHeight: Th.minTap)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Close")
        .accessibilityIdentifier("now-playing-close")
    }

    /// Drag the top of the page (handle and cover) down to close it, as a sheet closes.
    private var closeDrag: some Gesture {
        DragGesture(minimumDistance: 8)
            .onChanged { pull = max(0, $0.translation.height) }
            .onEnded { value in
                if value.translation.height > Self.closeAt || value.predictedEndTranslation.height > Self.closeAt * 2.5 {
                    dismiss()
                } else {
                    withAnimation(.spring(response: 0.35, dampingFraction: 0.85)) { pull = 0 }
                }
            }
    }

    /// The cover fills the column's width, square; it shrinks a little while paused.
    private func bigCover(_ now: Now) -> some View {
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
            .matchedGeometryEffect(id: "cover", in: art)
            .scaleEffect(now.isPlaying || now.track == nil ? 1 : Th.npPausedScale)
            .frame(maxWidth: .infinity)
            .id(now.track?.videoId)
            .transition(.opacity)
    }

    private func miniHeader(_ now: Now) -> some View {
        HStack(spacing: Th.s12) {
            Cover(url: now.track?.cover, px: 192, size: Th.npMiniCover, radius: Th.rShelfCover)
                .matchedGeometryEffect(id: "cover", in: art)
            VStack(alignment: .leading, spacing: 2) {
                Text(now.track?.title ?? "Nothing playing").style(Th.npHeaderTitle).lineLimit(1)
                if let track = now.track { subLinks(track, style: Th.secondary) }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            HStack(spacing: 0) { trackButtons(now) }
                .padding(.trailing, -(Th.minTap - Th.npRound) / 2)
        }
    }

    private func meta(_ now: Now) -> some View {
        HStack(alignment: .center, spacing: Th.s12) {
            VStack(alignment: .leading, spacing: Th.s4) {
                Text(now.track?.title ?? "Nothing playing").style(Th.npTitle390).lineLimit(1)
                if let track = now.track { subLinks(track, style: Th.npSub390) }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            HStack(spacing: 0) { trackButtons(now) }
                .padding(.trailing, -(Th.minTap - Th.npRound) / 2)
        }
    }

    /// The heart and "more", round glass buttons.
    @ViewBuilder private func trackButtons(_ now: Now) -> some View {
        if let track = now.track {
            let liked = model.isLiked(track)
            Button { model.toggleLike(track) } label: {
                Glyph(icon: .heart, size: Th.icon, fill: liked, color: liked ? Th.accent : Th.text)
                    .roundGlass()
            }
            .buttonStyle(.plain)
            .accessibilityLabel(liked ? "Remove from Likes" : "Like")
            .accessibilityIdentifier("now-playing-like")
            Menu {
                AddToPlaylistMenu(track: track)
                downloadItem(track)
                moreItems(track)
            } label: {
                Glyph(icon: .more, size: Th.icon, color: Th.text).roundGlass()
            }
            .accessibilityLabel("More")
            .accessibilityIdentifier("now-playing-more")
        }
    }

    /// The rest of the Mac's Now Playing menu: Start radio, the album and artist pages, and Copy link.
    @ViewBuilder private func moreItems(_ track: Track) -> some View {
        if let id = track.videoId, track.kind == .song {
            Button("Start radio") { startRadio(from: id) }
        }
        if let album = track.albumId {
            Button("Go to album") { opened = OpenedPage(page: .album(album)) }
        }
        if let artist = track.artistId {
            Button("Go to artist") { opened = OpenedPage(page: .artist(artist)) }
        }
        if let link = track.songLink {
            Button("Copy link") {
                UIPasteboard.general.string = link
                player.showNotice("Link copied", seconds: 2)
            }
        }
    }

    /// "Start radio": songs that follow from this one replace the queue, as the row menus' Start radio does.
    private func startRadio(from videoId: String) {
        Task {
            do {
                let list = try await Browse(session: session).radio(videoId)
                guard let first = list.firstIndex(where: ShelfQueue.playable), let client = session.client else {
                    player.showNotice("No radio for this song")
                    return
                }
                player.play(list, at: first, client: client)
            } catch ClientError.unauthorized {
                session.signedOut()
            } catch {
                player.showNotice("Radio failed: \(Browse.message(error))")
            }
        }
    }

    @ViewBuilder private func downloadItem(_ track: Track) -> some View {
        if DownloadMenu.offers(track) {
            let store = DownloadStore.shared
            switch store.state(of: track.videoId ?? "") {
            case .some(.done):
                Button("Remove download", role: .destructive) { store.remove(track.videoId ?? "") }
            case .some(.waiting):
                Button("Downloading to iPhone") {}.disabled(true)
            case .some(.failed), .none:
                Button("Download to iPhone") {
                    guard let client = session.client else { return }
                    Task { await store.download(track, client: client) }
                }
            }
        }
    }

    /// The artists, then the album (the Mac's `sub_parts`). The artists open the first artist's page (the only
    /// artist id a song carries) and the album its album page; a part without an id is plain text.
    @ViewBuilder private func subLinks(_ track: Track, style: Th.TypeStyle) -> some View {
        let album = track.album ?? ""
        if !track.artistLine.isEmpty || !album.isEmpty {
            HStack(spacing: 0) {
                if !track.artistLine.isEmpty {
                    subPart(track.artistLine, style: style, page: track.artistId.map(Track.Page.artist),
                            hint: "Opens the artist", id: "now-playing-artist")
                        .layoutPriority(1)
                }
                if !album.isEmpty {
                    subPart((track.artistLine.isEmpty ? "" : " · ") + album, style: style,
                            page: track.albumId.map(Track.Page.album), hint: "Opens the album", id: "now-playing-album")
                }
            }
        }
    }

    @ViewBuilder private func subPart(_ text: String, style: Th.TypeStyle, page: Track.Page?, hint: String,
                                      id: String) -> some View {
        let label = Text(text).style(style, Th.text2).lineLimit(1)
        if let page {
            Button { opened = OpenedPage(page: page) } label: { label }
                .buttonStyle(.plain)
                .accessibilityHint(hint)
                .accessibilityIdentifier(id)
        } else {
            label
        }
    }

    // MARK: Middle: lyrics or the queue

    @ViewBuilder private func middle(_ now: Now) -> some View {
        switch model.tab {
        case .lyrics: lyrics(now)
        case .upNext: queue(now)
        case .cover: EmptyView()
        }
    }

    @ViewBuilder private func lyrics(_ now: Now) -> some View {
        switch lyricsLoad(now) {
        case .ready(.some(let lyrics)) where lyrics.synced:
            LyricLines(lyrics: lyrics, time: seekDrag ?? now.time, isPlaying: now.isPlaying && seekDrag == nil,
                       style: Th.npLyricBig, rest: Th.npLyricRest, blur: Th.npLyricBlur, gap: Th.npLyricBigGap) {
                player.seek(to: $0)
            }
            // The sheet takes the height it is offered (min 0 and max ∞), so the header and the controls stay where
            // they are; it fades out under the header and over the controls, as Up next does.
            .frame(minHeight: 0, maxHeight: .infinity, alignment: .top)
            .frame(maxWidth: .infinity)
            .clipped()
            .edgeFades()
        case .ready(.some(let lyrics)):
            plainLyrics(lyrics)
        case .ready(.none), .failed:
            Text("No lyrics for this song").style(Th.npSub390, Th.text2)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        case .loading:
            ProgressView().tint(Th.text2).frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    /// What is known about the shown song's lyrics; lyrics kept for another song don't count.
    private func lyricsLoad(_ now: Now) -> LyricsLoad {
        guard let kept = model.lyrics, kept.id == now.track?.videoId else { return .loading }
        return kept.load
    }

    /// Lyrics without times can't follow the song, so the whole text scrolls, with where the words came from under it.
    private func plainLyrics(_ lyrics: Lyrics) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Th.s12) {
                Text(lyrics.lines.map(\.text).joined(separator: "\n")).style(Th.lyric390, Th.text2)
                Text("Plain lyrics from \(Self.sourceName(lyrics.source))").style(Th.secondarySm, Th.text2)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.vertical, Th.s16)
        }
        .scrollIndicators(.hidden)
        .edgeFades()
    }

    /// "lrclib" is written "LRCLIB"; other sources as the server names them.
    private static func sourceName(_ source: String) -> String {
        source.lowercased() == "lrclib" ? "LRCLIB" : source
    }

    /// Shuffle and Autoplay, then every song after this one with its cover. Tap one to play it, drag one to move it,
    /// swipe one away to take it out.
    private func queue(_ now: Now) -> some View {
        let q = player.editableQueue
        return VStack(alignment: .leading, spacing: Th.s12) {
            HStack(alignment: .center, spacing: Th.s8) {
                VStack(alignment: .leading, spacing: 0) {
                    Text("Up next").style(Th.npSection)
                    if !now.upcoming.isEmpty {
                        Text(now.upcoming.count == 1 ? "1 song" : "\(now.upcoming.count) songs").style(Th.secondary, Th.text2)
                    }
                }
                Spacer(minLength: 0)
                if let q {
                    QueueChip(icon: .shuffle, label: "Shuffle", on: false) { q.shuffleUpcoming() }
                        .disabled(now.upcoming.count < 2)
                        .accessibilityIdentifier("queue-shuffle")
                    QueueChip(icon: .infinity, label: "Autoplay", on: q.autoplay) { q.setAutoplay(!q.autoplay) }
                        .accessibilityIdentifier("queue-autoplay")
                }
            }
            if now.upcoming.isEmpty {
                Text(q?.autoplay == false ? "Nothing queued. Turn on Autoplay to keep the music going."
                                          : "Nothing queued yet. Autoplay adds songs like this one.")
                    .style(Th.bodySm, Th.text2)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
                    .padding(.top, Th.s8)
            } else {
                List {
                    ForEach(Array(now.upcoming.enumerated()), id: \.offset) { k, track in
                        QueueRow(track: track)
                            .contentShape(Rectangle())
                            .onTapGesture { q?.jumpUpcoming(k) }
                            .listRowBackground(Color.clear)
                            .listRowSeparator(.hidden)
                            .frame(height: Th.npRowH)
                            .listRowInsets(EdgeInsets())
                            .accessibilityAction(named: "Play now") { q?.jumpUpcoming(k) }
                    }
                    .onMove { from, to in
                        guard let f = from.first else { return }
                        q?.moveUpcoming(from: f, to: to > f ? to - 1 : to)
                    }
                    .onDelete { rows in rows.sorted(by: >).forEach { q?.removeUpcoming($0) } }
                }
                .listStyle(.plain)
                .contentMargins(.top, Th.s8, for: .scrollContent)
                .scrollContentBackground(.hidden)
                .scrollIndicators(.hidden)
                .edgeFades()
                .accessibilityIdentifier("queue-list")
            }
        }
    }

    // MARK: Times, transport and the bottom row

    private func times(_ now: Now) -> some View {
        HStack(spacing: 0) {
            Text(Self.clock(seekDrag ?? now.time)).monospacedDigit().style(Th.npTime, Th.npTimeInk)
            Spacer(minLength: 0)
            Text(now.track == nil ? "" : "-" + Self.clock(max(0, now.duration - (seekDrag ?? now.time))))
                .monospacedDigit().style(Th.npTime, Th.npTimeInk)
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
            Button { player.previous() } label: { Glyph(icon: .skipBack, size: Th.npSkip, fill: true) }
                .buttonStyle(IconButton(box: Th.touchTransport))
                .accessibilityLabel("Previous")
                .accessibilityIdentifier("now-playing-previous")
            Spacer(minLength: 0)
            Button { player.toggle() } label: {
                Glyph(icon: now.isPlaying ? .pause : .play, size: Th.iconPlay390, fill: true, color: Th.inverse)
            }
            .buttonStyle(PlayButton())
            .accessibilityLabel(now.isPlaying ? "Pause" : "Play")
            .accessibilityIdentifier("now-playing-play")
            Spacer(minLength: 0)
            // Under Repeat All the last song's Next goes back to the first.
            let canNext = !now.upcoming.isEmpty || (player.editableQueue?.repeatMode == .all && now.track != nil)
            Button { player.next() } label: { Glyph(icon: .skipForward, size: Th.npSkip, fill: true) }
                .buttonStyle(IconButton(box: Th.touchTransport))
                .disabled(!canNext)
                .opacity(canNext ? 1 : Th.disabled)
                .accessibilityLabel("Next")
                .accessibilityIdentifier("now-playing-next")
            Spacer(minLength: 0)
        }
    }

    /// The phone's volume, as Apple Music's player has it: iOS's own slider between the quiet and loud speakers.
    private var volume: some View {
        HStack(spacing: Th.s12) {
            Glyph(icon: .speakerNone, size: Th.icon, color: Th.text2)
            SystemVolume().frame(height: Th.npVolumeH)
            Glyph(icon: .speakerHigh, size: Th.icon, color: Th.text2)
        }
        .accessibilityElement(children: .contain)
    }

    /// Lyrics, the sleep timer, Repeat, the speaker picker and Up next. The open one sits on glass.
    private func bottomRow(_ now: Now) -> some View {
        HStack(spacing: 0) {
            bottomButton(.quotes, "Lyrics", on: model.tab == .lyrics, id: "now-playing-tab-lyrics") {
                model.tab = model.tab == .lyrics ? .cover : .lyrics
            }
            Spacer(minLength: 0)
            sleepMenu(now)
            Spacer(minLength: 0)
            repeatButton
            Spacer(minLength: 0)
            SpeakerPicker()
                .frame(width: Th.minTap, height: Th.minTap)
                .accessibilityLabel("Speaker")
                .accessibilityIdentifier("now-playing-speaker")
            Spacer(minLength: 0)
            bottomButton(.queue, "Up next", on: model.tab == .upNext, id: "now-playing-tab-up-next") {
                model.tab = model.tab == .upNext ? .cover : .upNext
            }
        }
        .padding(.horizontal, Th.s24)
    }

    private func bottomButton(_ icon: Icon, _ label: String, on: Bool, id: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Glyph(icon: icon, size: Th.npBarIcon, fill: true, color: on ? Th.accent : Th.npBarInk)
                .frame(width: Th.minTap, height: Th.minTap)
                .modifier(OnGlass(on: on))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
        .accessibilityAddTraits(on ? .isSelected : [])
        .accessibilityIdentifier(id)
    }

    /// Repeat (the Mac's `CycleRepeat`): a tap goes Off, All (the queue loops), One (the song loops). Accent while on,
    /// as the sleep timer's moon; One shows the repeat-once glyph.
    @ViewBuilder private var repeatButton: some View {
        let mode = player.editableQueue?.repeatMode ?? .off
        Button { player.editableQueue?.cycleRepeat() } label: {
            Glyph(icon: mode == .one ? .repeatOnce : .repeatAll, size: Th.npBarIcon, fill: true,
                  color: mode == .off ? Th.npBarInk : Th.accent)
                .frame(width: Th.minTap, height: Th.minTap)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(player.editableQueue == nil)
        .accessibilityLabel("Repeat")
        .accessibilityValue(mode == .off ? "Off" : mode == .all ? "All" : "One")
        .accessibilityIdentifier("now-playing-repeat")
    }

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
            Glyph(icon: .moon, size: Th.npBarIcon, fill: true, color: model.sleep == nil ? Th.npBarInk : Th.accent)
                .frame(width: Th.minTap, height: Th.minTap)
                .contentShape(Rectangle())
        }
        .disabled(now.track == nil && model.sleep == nil)
        .accessibilityLabel("Sleep timer")
        .accessibilityIdentifier("now-playing-sleep")
    }
}

/// One song in Up next: its cover, title and artists, and the handle that says it can be dragged.
private struct QueueRow: View {
    let track: Track

    var body: some View {
        HStack(spacing: Th.s12) {
            Cover(url: track.cover, px: 144, size: Th.npQueueCover, radius: Th.s8)
            VStack(alignment: .leading, spacing: 1) {
                Text(track.title).style(Th.npSub390).lineLimit(1)
                if !track.artistLine.isEmpty {
                    Text(track.artistLine).style(Th.bodySm, Th.text2).lineLimit(1)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Glyph(icon: .list, size: Th.npBarIcon - 4, color: Th.npHandleInk)
                .frame(width: Th.s24, height: Th.minTap, alignment: .trailing)
                .accessibilityHidden(true)
        }
        .accessibilityElement(children: .combine)
    }
}

/// Shuffle or Autoplay above the queue: a glass capsule, white while it is on (as Apple Music's queue buttons).
private struct QueueChip: View {
    let icon: Icon
    let label: String
    let on: Bool
    let action: () -> Void
    @Environment(\.isEnabled) private var enabled

    var body: some View {
        Button(action: action) {
            HStack(spacing: Th.s6) {
                Glyph(icon: icon, size: Th.icon, color: on ? Th.accent : Th.text.opacity(0.9))
                Text(label).style(Th.buttonSm, on ? Th.accent : Th.text.opacity(0.9))
            }
            .padding(.horizontal, Th.s12)
            .frame(height: Th.npPillH)
            .frame(minHeight: Th.minTap)
            .background { Capsule().fill(on ? Th.accent.opacity(0.18) : Color.white.opacity(0.14)) }
            .overlay { Capsule().strokeBorder(on ? Th.accent : Color.white.opacity(0.3), lineWidth: Th.lineW) }
            .glass(Capsule(), interactive: true)
            .contentShape(Capsule())
            .opacity(enabled ? 1 : Th.disabled)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
        .accessibilityAddTraits(on ? .isSelected : [])
    }
}

/// The bottom row's open button sits on a round glass.
private struct OnGlass: ViewModifier {
    let on: Bool
    func body(content: Content) -> some View {
        if on { content.glass(Circle()) } else { content }
    }
}

/// The Mac's speaker picker (`PickSpeaker`): iOS's AirPlay button, which lists the phone, Bluetooth and AirPlay
/// speakers. Drawn in the bar's ink; the accent while audio plays somewhere other than the phone.
private struct SpeakerPicker: UIViewRepresentable {
    func makeUIView(context: Context) -> AVRoutePickerView {
        let view = AVRoutePickerView()
        view.tintColor = UIColor(Th.npBarInk)
        view.activeTintColor = UIColor(Th.accent)
        view.prioritizesVideoDevices = false
        return view
    }

    func updateUIView(_ view: AVRoutePickerView, context: Context) {}
}

/// iOS's volume slider (`MPVolumeView`), in white. It draws nothing in the Simulator, which has no audio route.
private struct SystemVolume: UIViewRepresentable {
    func makeUIView(context: Context) -> MPVolumeView {
        let view = MPVolumeView(frame: .zero)
        view.tintColor = .white
        return view
    }

    func updateUIView(_ view: MPVolumeView, context: Context) {}
}

private extension View {
    /// A round glass button: the glyph in a 34 pt glass circle, in a 44 pt tap target.
    /// The lyrics and the queue fade out where they run under the header and over the controls.
    func edgeFades() -> some View {
        mask {
            VStack(spacing: 0) {
                LinearGradient(colors: [.clear, .black], startPoint: .top, endPoint: .bottom).frame(height: Th.npEdgeFade)
                Color.black
                LinearGradient(colors: [.black, .clear], startPoint: .top, endPoint: .bottom).frame(height: Th.npEdgeFade)
            }
        }
    }

    func roundGlass() -> some View {
        frame(width: Th.npRound, height: Th.npRound)
            .glass(Circle(), interactive: true)
            .frame(width: Th.minTap, height: Th.minTap)
            .contentShape(Rectangle())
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

/// An artist or album page opened from Now Playing.
private struct OpenedPage: Identifiable {
    let page: Track.Page
    var id: Track.Page { page }
}

/// Synced lyrics as one sheet, Apple Music's way: every line, the sung one lit and kept near the top as the song
/// moves. A tap on a line plays the song from it (the Mac's lyric buttons, the web's `onclick`). Scrolling by hand
/// shows the rest; the sheet follows the song again a few seconds after the finger stops.
private struct LyricLines: View {
    let lyrics: Lyrics
    /// The player's clock. It moves twice a second, so the position between two ticks is carried on from the last one.
    let time: Double
    let isPlaying: Bool
    var style = Th.lyric390
    var rest = Th.lyricFar
    var blur: CGFloat = 0
    var gap = Th.npLyricGap390
    /// Jump the song to a line's time.
    let seek: (Double) -> Void

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var tickedAt = Date()
    /// When the listener last scrolled the sheet by hand.
    @State private var scrolledAt: Date?

    /// The highlight moves this early, as on the Mac.
    private static let lead = 0.15
    /// The longest the position is carried on without a tick.
    private static let carry = 0.6
    /// Where the sung line sits: a little below the top, so the line before it still shows.
    private static let anchor = UnitPoint(x: 0, y: 0.12)
    /// After a hand scroll, the sheet waits this long before it follows the song again.
    private static let handHold: TimeInterval = 4

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView {
                TimelineView(.animation(minimumInterval: 0.1, paused: !isPlaying)) { context in
                    let since = min(max(context.date.timeIntervalSince(tickedAt), 0), Self.carry)
                    let current = lyrics.line(at: time + (isPlaying ? since : 0) + Self.lead)
                    VStack(alignment: .leading, spacing: gap) {
                        ForEach(lyrics.lines.indices, id: \.self) { index in
                            line(index, lit: index == current)
                        }
                    }
                    .padding(.vertical, Th.s24)
                    .onAppear { proxy.scrollTo(current ?? 0, anchor: Self.anchor) }
                    .onChange(of: current) { _, new in follow(new, proxy) }
                }
            }
            .scrollIndicators(.hidden)
            .simultaneousGesture(DragGesture(minimumDistance: 4).onChanged { _ in scrolledAt = Date() })
        }
        .onChange(of: time) { tickedAt = Date() }
    }

    private func line(_ index: Int, lit: Bool) -> some View {
        let line = lyrics.lines[index]
        return Button {
            guard let t = line.t else { return }
            scrolledAt = nil   // the song moves to this line, and the sheet follows it
            seek(t)
        } label: {
            // Its full height: a line too long for one row wraps rather than ending in "…".
            Text(Self.words(line)).style(style, lit ? Th.text : rest)
                .fixedSize(horizontal: false, vertical: true)
                .blur(radius: lit ? 0 : blur)
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(line.t == nil)
        .accessibilityHint("Plays from this line")
        .id(index)
    }

    /// Keep the sung line in view, unless the listener scrolled away a moment ago.
    private func follow(_ index: Int?, _ proxy: ScrollViewProxy) {
        guard let index else { return }
        if let scrolledAt, Date().timeIntervalSince(scrolledAt) < Self.handHold { return }
        withAnimation(reduceMotion ? nil : .timingCurve(0.25, 1, 0.5, 1, duration: Th.motionLyric)) {
            proxy.scrollTo(index, anchor: Self.anchor)
        }
    }

    /// A line with no words is an instrumental break.
    private static func words(_ line: LyricLine) -> String {
        line.text.trimmingCharacters(in: .whitespaces).isEmpty ? "♪" : line.text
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
            Capsule().fill(Th.npRail)
                .overlay(alignment: .leading) {
                    Rectangle().fill(Th.text).frame(width: geo.size.width * CGFloat(shown / length))
                }
                .clipShape(Capsule())
                .frame(height: Th.npSeekH)
                .overlay(alignment: .leading) {
                    if drag != nil {
                        Circle().fill(Th.text).frame(width: Th.npSeekThumb, height: Th.npSeekThumb)
                            .offset(x: geo.size.width * CGFloat(shown / length) - Th.npSeekThumb / 2)
                    }
                }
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
