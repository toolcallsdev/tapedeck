import SwiftUI
import TapeDeckKit

/// A song row of the album, playlist and artist pages. Three looks: a track number (album, 56 pt, separators
/// inset to the title), art (playlist, 56 pt, the same pitch and separators), a rank and art (an artist's Popular, 64 pt). The playing song's
/// number or rank gives way to the equaliser and its title turns mint. A long press opens the same actions as "...".
struct DetailTrackRow: View {
    enum Lead { case number(Int), art, rank(Int) }

    @Environment(Player.self) private var player
    let track: Track
    let lead: Lead
    var sub: String? = nil
    /// A third line: why the song is here (a Flow's songs).
    var note: String? = nil
    var here: Track.Page? = nil
    let play: () -> Void

    var body: some View {
        let current = player.isCurrent(track)
        HStack(spacing: 0) {
            Button(action: play) {
                HStack(spacing: spacing) {
                    leading(current)
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 6) {
                            if current, case .art = lead { EqualizerGlyph(playing: player.isPlaying, size: 12) }
                            Text(track.title).font(titleFont).foregroundStyle(current ? DS.accent : DS.text).lineLimit(1)
                        }
                        if let sub, !sub.isEmpty { Text(sub).font(DS.rowSubtitle).foregroundStyle(DS.text2).lineLimit(1) }
                        if let note, !note.isEmpty {
                            Text(note).font(DS.small).foregroundStyle(DS.accent.opacity(0.85)).lineLimit(1)
                        }
                    }
                    .padding(.vertical, note == nil ? 0 : 8)
                    Spacer(minLength: 0)
                }
                .padding(.leading, leadPad)
                .frame(minHeight: height)
                .contentShape(Rectangle())
            }
            .buttonStyle(RowPress())
            BrowseMore(track: track, here: here, playlists: true)
        }
        .padding(.trailing, 8)
        .overlay(alignment: .bottom) {
            if let inset = separator { DS.divider.frame(height: 0.5).padding(.leading, inset).padding(.trailing, 16) }
        }
        .contextMenu { BrowseMenuItems(track: track, here: here, playlists: true) }
        .keepsStart(of: track)
    }

    @ViewBuilder private func leading(_ current: Bool) -> some View {
        switch lead {
        case .number(let n):
            ZStack {
                if current { EqualizerGlyph(playing: player.isPlaying, size: 14) }
                else { Text(String(n)).font(DS.font(17)).monospacedDigit().foregroundStyle(DS.text2) }
            }
            .frame(width: 28)
        case .art:
            Cover(url: track.cover, px: 144, size: DS.rowArt, radius: DS.rArt)
        case .rank(let n):
            ZStack {
                if current { EqualizerGlyph(playing: player.isPlaying, size: 14) }
                else { Text(String(n)).font(DS.rowTitle).monospacedDigit().foregroundStyle(DS.text) }
            }
            .frame(width: 24)
            Cover(url: track.cover, px: 144, size: DS.rowArt, radius: DS.rArt)
        }
    }

    private var spacing: CGFloat {
        switch lead { case .number: 10; case .art: 12; case .rank: 6 }
    }
    private var leadPad: CGFloat {
        switch lead { case .number: 14; case .art: 16; case .rank: 12 }
    }
    private var height: CGFloat {
        switch lead { case .number, .art: 56; case .rank: 64 }
    }
    private var titleFont: Font {
        switch lead { case .number, .art: DS.font(17); case .rank: DS.rowTitle }
    }
    /// Where the hairline under the row starts: at the title.
    private var separator: CGFloat? {
        switch lead { case .number: 52; case .art: 76; case .rank: nil }
    }
}

/// The row's pressed fill.
struct RowPress: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label.background(configuration.isPressed ? Color.white.opacity(0.08) : .clear)
    }
}

/// What a song's "..." menu and long-press menu offer: queue, playlists, the pages it belongs to, its link.
struct BrowseMenuItems: View {
    @Environment(BrowseActions.self) private var actions
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    let track: Track
    var here: Track.Page? = nil
    /// Offer "Add to playlist" (the page must have `.playlistActions()`).
    var playlists = false

    var body: some View {
        let radio = track.kind == .song ? track.videoId : nil
        let album = track.kind == .album ? nil : track.albumId.map(Track.Page.album).flatMap { $0 == here ? nil : $0 }
        let artist = track.artistId.map(Track.Page.artist).flatMap { $0 == here ? nil : $0 }
        if QueueController.playable(track) { QueueMenuItems(track: track) }
        if playlists { AddToPlaylistMenu(track: track) }
        if let radio { Button("Start radio") { actions.radio(from: radio, session: session, player: player) } }
        if let album { Button("Go to album") { actions.open(album) } }
        if let artist { Button("Go to artist") { actions.open(artist) } }
        TasteMenuItems(track: track)
        if let link = track.songLink { Button("Copy link") { UIPasteboard.general.string = link } }
    }
}
