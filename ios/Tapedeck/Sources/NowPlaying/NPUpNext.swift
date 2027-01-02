import SwiftUI
import TapeDeckKit

/// Up Next, Apple Music's way (spec §13): four equal capsule toggles (Shuffle, Repeat, Autoplay, Sleep timer), on =
/// a light capsule with a dark glyph; then the playing song, "Continue Playing" and every song after this one in 56 pt
/// rows with a reorder handle. Tap a row to play it, drag one (long press) to move it, swipe one away to take it out.
/// Everything under the toggles scrolls: a small screen or large text leaves no height for a list under fixed headings.
/// In a book its chapters come first, and the toggles, which are about songs, go. The list fades out above the scrubber. Nothing here reads the clock, so a drag never fights a redraw.
struct NPUpNext: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    @State private var model = NowPlayingModel.shared
    /// The short explanation shown under the toggles after one is used.
    @State private var hint: Hint?

    struct Hint: Equatable {
        var symbol: String
        var title: String
        var line: String
    }

    var body: some View {
        let now = model.now(session: session, player: player)
        let q = player.editableQueue
        VStack(alignment: .leading, spacing: 0) {
            if now.track?.book == nil { modes(q, now).padding(.horizontal, NP.inset) }
            list(NPQueueEntry.make(now.upcoming), q, now)
        }
        .overlay(alignment: .top) {
            if let hint {
                bubble(hint)
                    .padding(.top, NP.modeH + 8)
                    .padding(.horizontal, NP.inset - 8)
                    .transition(.opacity.combined(with: .scale(scale: 0.96, anchor: .top)))
            }
        }
        .animation(.spring(response: 0.35, dampingFraction: 0.85), value: hint)
        .task(id: hint) {
            guard hint != nil else { return }
            try? await Task.sleep(for: .seconds(3))
            if !Task.isCancelled { hint = nil }
        }
    }

    /// "3 songs · Autoplay on": what is queued and what happens after it (above the songs, clear of the fade).
    private func continueLine(_ count: Int, autoplay: Bool) -> String {
        let songs = count == 0 ? "No songs" : count == 1 ? "1 song" : "\(count) songs"
        return "\(songs) \u{00B7} Autoplay \(autoplay ? "on" : "off")"
    }

    // MARK: The four toggles

    private func modes(_ q: QueueController?, _ now: NowPlayingModel.Now) -> some View {
        let repeatMode = q?.repeatMode ?? .off
        return HStack(spacing: NP.modeGap) {
            Button {
                Haptic.light()
                q?.shuffleUpcoming()
                hint = Hint(symbol: "shuffle", title: "Shuffled", line: "The songs after this one are in a new order.")
            } label: { capsule("shuffle", on: false) }
            .buttonStyle(PressScale(scale: 0.94))
            .disabled(now.upcoming.count < 2)
            .opacity(now.upcoming.count < 2 ? 0.45 : 1)
            .accessibilityLabel("Shuffle")
            .accessibilityIdentifier("queue-shuffle")

            Button {
                Haptic.selection()
                q?.cycleRepeat()
                let mode = q?.repeatMode ?? .off
                hint = switch mode {
                case .off: Hint(symbol: "repeat", title: "Repeat is Off", line: "The queue ends after its last song.")
                case .all: Hint(symbol: "repeat", title: "Repeating All", line: "The queue starts over when it ends.")
                case .one: Hint(symbol: "repeat.1", title: "Repeating This Song", line: "This song plays again and again.")
                }
            } label: { capsule(repeatMode == .one ? "repeat.1" : "repeat", on: repeatMode != .off) }
            .buttonStyle(PressScale(scale: 0.94))
            .disabled(q == nil)
            .accessibilityLabel("Repeat")
            .accessibilityValue(repeatMode == .off ? "Off" : repeatMode == .all ? "All" : "One")
            .accessibilityIdentifier("queue-repeat")

            Button {
                Haptic.selection()
                let on = !(q?.autoplay ?? true)
                q?.setAutoplay(on)
                hint = on ? Hint(symbol: "infinity", title: "Autoplay is On",
                                 line: "Songs like this one keep playing when the queue ends.")
                          : Hint(symbol: "infinity", title: "Autoplay is Off", line: "The music stops when the queue ends.")
            } label: { capsule("infinity", on: q?.autoplay ?? false) }
            .buttonStyle(PressScale(scale: 0.94))
            .disabled(q == nil)
            .accessibilityLabel("Autoplay")
            .accessibilityAddTraits((q?.autoplay ?? false) ? .isSelected : [])
            .accessibilityIdentifier("queue-autoplay")

            NPSleepMenu { on in capsule(on ? "moon.zzz.fill" : "moon.zzz", on: on) }
        }
    }

    private func capsule(_ symbol: String, on: Bool) -> some View {
        Image(systemName: symbol)
            .font(.system(size: 17, weight: .semibold))
            .foregroundStyle(on ? NP.toggleInk : .white)
            .frame(maxWidth: .infinity)
            .frame(height: NP.modeH)
            .background(Capsule().fill(on ? NP.modeOn : NP.modeIdle))
            .contentShape(Capsule())
            .animation(.easeOut(duration: 0.2), value: on)
    }

    private func bubble(_ hint: Hint) -> some View {
        HStack(alignment: .top, spacing: 12) {
            Image(systemName: hint.symbol).font(.system(size: 22, weight: .semibold)).foregroundStyle(.white)
                .frame(width: 30)
                .padding(.top, 2)
            VStack(alignment: .leading, spacing: 2) {
                Text(hint.title).font(DS.font(17, .semibold, relativeTo: .headline)).foregroundStyle(.white)
                Text(hint.line).font(DS.font(15, .regular, relativeTo: .subheadline)).foregroundStyle(NP.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Button { self.hint = nil } label: {
                Image(systemName: "xmark").font(.system(size: 13, weight: .bold)).foregroundStyle(NP.secondary)
                    .frame(width: 28, height: 28)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Close")
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 14)
        .background(RoundedRectangle(cornerRadius: 24, style: .continuous).fill(Color(white: 0.16).opacity(0.94)))
        .shadow(color: .black.opacity(0.3), radius: 16, y: 6)
        .accessibilityElement(children: .combine)
    }

    // MARK: The list

    private func list(_ entries: [NPQueueEntry], _ q: QueueController?, _ now: NowPlayingModel.Now) -> some View {
        ScrollViewReader { proxy in
        List {
            if let book = now.track?.book, book.chapters.count > 1 { NPChapters(book: book, proxy: proxy) }
            Group {
                if let track = now.track, (track.book?.chapters.count ?? 0) < 2 {
                    VStack(alignment: .leading, spacing: 0) {
                        Text("Playing").font(NP.section).foregroundStyle(.white)
                            .padding(.horizontal, NP.inset).padding(.top, 16).padding(.bottom, 4)
                            .accessibilityAddTraits(.isHeader)
                        NPQueueRow(track: track, playing: true, isPlaying: now.isPlaying)
                            .padding(.leading, NP.inset - 8).padding(.trailing, NP.inset - 16)
                    }
                }
                if now.track?.book == nil || !entries.isEmpty { VStack(alignment: .leading, spacing: 2) {
                    Text("Continue Playing").font(NP.section).foregroundStyle(.white)
                        .accessibilityAddTraits(.isHeader)
                    Text(continueLine(entries.count, autoplay: q?.autoplay ?? true))
                        .font(NP.rowArtist).foregroundStyle(NP.secondary).lineLimit(1)
                }
                .padding(.horizontal, NP.inset)
                .padding(.top, 16)
                .padding(.bottom, 8) }
                if entries.isEmpty, now.track?.book == nil {
                    NPEmpty(symbol: "music.note.list", title: "Nothing Up Next",
                            line: q?.autoplay == false ? "Turn on Autoplay to keep the music going."
                                                       : "Autoplay adds songs like this one.")
                        .padding(.top, 20)
                }
            }
            .listRowBackground(Color.clear)
            .listRowSeparator(.hidden)
            .listRowInsets(EdgeInsets())
            ForEach(entries) { entry in
                NPQueueRow(track: entry.track)
                    .contentShape(Rectangle())
                    .onTapGesture { Haptic.light(); q?.jumpUpcoming(entry.k) }
                    .listRowBackground(Color.clear)
                    .listRowSeparator(.hidden)
                    .listRowInsets(EdgeInsets(top: 0, leading: NP.inset, bottom: 0, trailing: NP.inset - 8))
                    .frame(height: NP.rowH)
                    .accessibilityAction(named: "Play now") { q?.jumpUpcoming(entry.k) }
            }
            .onMove { from, to in
                guard let f = from.first else { return }
                Haptic.selection()
                q?.moveUpcoming(from: f, to: to > f ? to - 1 : to)
            }
            .onDelete { rows in rows.sorted(by: >).forEach { q?.removeUpcoming($0) } }
        }
        }
        .listStyle(.plain)
        .environment(\.defaultMinListRowHeight, NP.rowH)
        .contentMargins(.top, 4, for: .scrollContent)
        .contentMargins(.bottom, NP.fade, for: .scrollContent)
        .scrollContentBackground(.hidden)
        .scrollIndicators(.hidden)
        .mask {
            VStack(spacing: 0) {
                LinearGradient(colors: [.clear, .black], startPoint: .top, endPoint: .bottom).frame(height: 8)
                Color.black
                LinearGradient(colors: [.black, .clear], startPoint: .top, endPoint: .bottom).frame(height: NP.fade)
            }
        }
        .accessibilityIdentifier("queue-list")
    }
}

/// One song after the playing one. Its id stays the same while the queue is reordered (the video id and which copy
/// of it this is), so moves and removals animate the right row.
struct NPQueueEntry: Identifiable {
    let id: String
    /// Its place among the songs after the playing one, as the queue counts them.
    let k: Int
    let track: Track

    static func make(_ upcoming: [Track]) -> [NPQueueEntry] {
        var seen: [String: Int] = [:]
        return upcoming.enumerated().map { k, track in
            let key = track.videoId ?? track.title
            let copy = seen[key, default: 0]
            seen[key] = copy + 1
            return NPQueueEntry(id: "\(key)#\(copy)", k: k, track: track)
        }
    }
}

/// A queue row: 48 pt cover, title over artist, and the handle that says it can be dragged.
private struct NPQueueRow: View {
    let track: Track
    /// The song that plays now: a light surface under it, the bars moving on its cover, a mint title, and its length
    /// where the others have a handle.
    var playing = false
    var isPlaying = false

    var body: some View {
        HStack(spacing: 12) {
            Cover(url: track.cover, px: 144, size: NP.rowArt, radius: NP.rowRadius)
                .overlay {
                    if playing {
                        RoundedRectangle(cornerRadius: NP.rowRadius).fill(NP.artShade)
                            .overlay { EqualizerGlyph(playing: isPlaying, size: 20) }
                    }
                }
            VStack(alignment: .leading, spacing: 1) {
                Text(track.title).font(playing ? NP.headTitle : NP.rowTitle).foregroundStyle(playing ? DS.accent : .white).lineLimit(1)
                Text(track.rowSubtitle).font(NP.rowArtist).foregroundStyle(NP.secondary).lineLimit(1)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            if playing {
                if track.book == nil, let length = track.duration, length > 0 {
                    Text(NowPlayingPage.clock(Double(length))).font(NP.time).foregroundStyle(NP.secondary)
                        .padding(.trailing, 6)
                        .accessibilityLabel(Text(Duration.seconds(length), format: .units(allowed: [.hours, .minutes, .seconds], width: .wide)))
                }
            } else {
                Image(systemName: "line.3.horizontal")
                    .font(.system(size: 17, weight: .regular))
                    .foregroundStyle(NP.handleInk)
                    .frame(width: 30, height: DS.minTap)
                    .accessibilityHidden(true)
            }
        }
        .padding(playing ? 8 : 0)
        .background { if playing { RoundedRectangle(cornerRadius: 12, style: .continuous).fill(NP.rowOn) } }
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(playing ? .isSelected : [])
    }
}
