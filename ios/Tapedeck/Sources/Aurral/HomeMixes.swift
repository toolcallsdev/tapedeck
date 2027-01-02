import SwiftUI
import TapeDeckKit

/// Home's "Start with a song": a strip of small tiles (44 pt cover, title, artist, chevron). A tap plays the song at once
/// and queues its radio behind it.
struct StartWithSongStrip: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    let songs: [Track]

    private static let width: CGFloat = 216

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Start with a song").font(DS.font(16, .bold, relativeTo: .headline)).foregroundStyle(DS.text)
                .padding(.horizontal, DS.inset)
                .accessibilityAddTraits(.isHeader)
            ScrollView(.horizontal, showsIndicators: false) {
                LazyHStack(spacing: 8) {
                    ForEach(Array(songs.enumerated()), id: \.offset) { _, t in tile(t) }
                }
                .scrollTargetLayout()
            }
            .contentMargins(.horizontal, DS.inset, for: .scrollContent)
            .scrollTargetBehavior(.viewAligned)
            .frame(height: 44)
        }
    }

    private func tile(_ t: Track) -> some View {
        let current = player.isCurrent(t)
        return Button { Haptic.light(); playWithRadio(t, session: session, player: player) } label: {
            HStack(spacing: 10) {
                Cover(url: t.cover, px: 144, size: 44, radius: 0)
                VStack(alignment: .leading, spacing: 0) {
                    Text(t.title).font(DS.font(14, .semibold, relativeTo: .subheadline)).foregroundStyle(current ? DS.accent : DS.text)
                    Text(t.rowSubtitle).font(DS.small).foregroundStyle(DS.text2)
                }
                .lineLimit(1)
                .frame(maxWidth: .infinity, alignment: .leading)
                Group {
                    if current { EqualizerGlyph(playing: player.isPlaying, size: 12) } else {
                        Image(systemName: "chevron.right").font(.system(size: 11, weight: .bold)).foregroundStyle(DS.text2)
                    }
                }
                .padding(.trailing, 12)
            }
            .frame(width: Self.width, height: 44)
            .background(DS.card)
            .clipShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(PressScale(scale: 0.98))
        // The tile keeps its 44 pt at every text size, as the dock does.
        .dynamicTypeSize(...DynamicTypeSize.xLarge)
        .accessibilityElement(children: .combine)
        .accessibilityHint("Plays it, then songs like it")
        .accessibilityIdentifier("start-with-song")
        .keepsStart(of: t)
    }
}

/// Plays a song at once, then puts its radio behind it, unless something else was chosen before the radio's answer came.
/// Without an answer the song still plays, and Autoplay goes on after it.
@MainActor func playWithRadio(_ track: Track, session: Session, player: Player) {
    guard let client = session.client, let id = track.videoId else { return }
    player.play([track], at: 0, client: client)
    Task {
        do {
            let list = try await Browse(session: session).radio(id)
            // A pause is no reason to drop the radio; another song or queue is.
            guard let queue = player.editableQueue, queue.index == 0, queue.tracks.first?.videoId == id, queue.current?.videoId == id else { return }
            queue.follow(with: list)
        } catch ClientError.unauthorized {
            session.signedOut()
        } catch {}
    }
}

/// Home's way to Flows and to Bridge two songs: two tiles in the shortcut grid's shape.
struct MixTiles: View {
    @Environment(Session.self) private var session
    let flows: () -> Void
    let bridge: () -> Void

    var body: some View {
        HStack(spacing: 8) {
            if session.has(.flows) { tile("water.waves", "Flows", "home-flows", flows) }
            if session.has(.songBridge) { tile(BridgeSheet.symbol, "Bridge two songs", "home-bridge", bridge) }
        }
        .padding(.horizontal, DS.inset)
    }

    private func tile(_ symbol: String, _ title: String, _ id: String, _ action: @escaping () -> Void) -> some View {
        Button { Haptic.light(); action() } label: {
            HStack(spacing: 0) {
                Image(systemName: symbol).font(.system(size: 20, weight: .semibold)).foregroundStyle(DS.accent)
                    .frame(width: 56, height: 56)
                    .background(DS.accent.opacity(0.14))
                Text(title).font(DS.font(14, .bold, relativeTo: .subheadline)).foregroundStyle(DS.text)
                    .lineLimit(2).multilineTextAlignment(.leading).padding(.horizontal, 10)
                Spacer(minLength: 0)
            }
            .frame(maxWidth: .infinity, minHeight: 56, maxHeight: 56, alignment: .leading)
            .background(DS.card)
            .clipShape(RoundedRectangle(cornerRadius: DS.rArt))
            .contentShape(Rectangle())
        }
        .buttonStyle(PressScale(scale: 0.98))
        .accessibilityIdentifier(id)
    }
}
