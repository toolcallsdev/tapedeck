import SwiftUI
import TapeDeckKit

/// Home's album of the day: one album out of the feed, the same one until midnight. Its cover, title and artist open its
/// page; Shuffle and Play start it from here. The card takes a little of the cover's colour, as the album's page does.
struct AlbumOfDayCard: View {
    private enum Start { case play, shuffle }

    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    @Environment(BrowseActions.self) private var actions
    let album: Track
    @State private var tint = DetailTint.neutral
    /// The button waiting for the album's songs.
    @State private var starting: Start?

    private static let art: CGFloat = 104

    var body: some View {
        // The album's songs are what is playing or paused.
        let here = album.albumId != nil && player.current?.albumId == album.albumId
        VStack(alignment: .leading, spacing: 12) {
            HomeSectionHeader(title: "Album of the day")
            HStack(spacing: 8) {
                Button { Haptic.light(); if let page = album.page { actions.open(page) } } label: {
                    HStack(spacing: 14) {
                        Cover(url: album.cover, px: 320, size: Self.art, radius: DS.rArt)
                        VStack(alignment: .leading, spacing: 3) {
                            Text(album.title).font(DS.font(18, .bold, relativeTo: .headline))
                                .foregroundStyle(here ? DS.accent : DS.text).lineLimit(2)
                            if !album.artistLine.isEmpty {
                                Text(album.artistLine).font(DS.rowSubtitle).foregroundStyle(DS.text.opacity(0.7)).lineLimit(1)
                            }
                        }
                        .multilineTextAlignment(.leading)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(PressScale(scale: DS.pressMedia))
                .accessibilityElement(children: .combine)
                .accessibilityHint("Opens the album")
                .accessibilityIdentifier("album-of-day")
                VStack(spacing: 8) {
                    Button { Haptic.light(); start(.shuffle) } label: {
                        Image(systemName: "shuffle").font(.system(size: 18, weight: .semibold)).foregroundStyle(DS.text)
                            .opacity(starting == .shuffle ? 0 : 1)
                            .overlay { if starting == .shuffle { ProgressView().controlSize(.small) } }
                            .frame(width: DS.minTap, height: DS.minTap)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(PressScale(scale: DS.pressChrome))
                    .accessibilityLabel("Shuffle \(album.title)")
                    .accessibilityIdentifier("album-of-day-shuffle")
                    PlayCircleButton(playing: here && player.isPlaying, size: DS.minTap, label: "Play \(album.title)") {
                        if here { player.toggle() } else { start(.play) }
                    }
                    .opacity(starting == .play ? 0.5 : 1)
                }
                .disabled(starting != nil)
            }
            .padding(12)
            .background {
                RoundedRectangle(cornerRadius: DS.rCard).fill(DS.surface)
                    .overlay {
                        RoundedRectangle(cornerRadius: DS.rCard)
                            .fill(LinearGradient(colors: [tint.opacity(0.75), tint.opacity(0.25)], startPoint: .leading, endPoint: .trailing))
                    }
            }
            .downloadMenu(album)
            .padding(.horizontal, DS.inset)
        }
        .task(id: album.cover) { await retint() }
    }

    private func retint() async {
        guard let cover = album.cover else { return }
        let src = session.demoFeed != nil ? URL(string: cover) : session.client?.coverURL(cover, px: 320)
        guard let src, let image = await CoverLoader.shared.load(src) else { return }
        withAnimation(.easeOut(duration: 0.3)) { tint = DetailTint.color(of: image) }
    }

    /// Asks for the album's songs and plays them, unless something else was chosen before they came.
    private func start(_ how: Start) {
        guard starting == nil, let id = album.albumId else { return }
        starting = how
        let choice = player.queue.newChoice()
        Task {
            defer { starting = nil }
            do {
                let found = try await Browse(session: session).album(id)
                guard player.queue.choice == choice else { return }
                let songs = found.tracks.filter(ShelfQueue.playable)
                guard !songs.isEmpty else { player.showNotice("No songs to play on \(album.title)"); return }
                actions.play(how == .shuffle ? songs.shuffled() : songs, at: 0, session: session, player: player, context: found.title)
            } catch ClientError.unauthorized {
                session.signedOut()
            } catch {
                if player.queue.choice == choice { player.showNotice("Couldn't play \(album.title): \(Browse.message(error))") }
            }
        }
    }
}
