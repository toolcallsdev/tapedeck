import SwiftUI
import TapeDeckKit

/// The one chip row under the field. `-TapedeckFilter Songs` and the other launch arguments use the raw values.
enum SearchChip: String, CaseIterable, Hashable {
    case all, songs, albums, artists, playlists

    var label: String { rawValue.prefix(1).uppercased() + rawValue.dropFirst() }

    var filter: SearchFilter {
        switch self {
        case .all, .playlists: .all
        case .songs: .songs
        case .albums: .albums
        case .artists: .artists
        }
    }
}

/// Spotify's results (`searchresults-1`, `-3`): 64 pt rows, a kind word in the grey line ("Song • Tame Impala"), the
/// top result first. "All" shows a few of each kind under a heading with "Show all"; a chip shows one kind.
struct SearchResultsList: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    @Environment(BrowseActions.self) private var actions
    let found: SearchAll
    let query: String
    let chip: SearchChip
    let showAll: (SearchChip) -> Void
    let remember: () -> Void
    @Binding var more: MoreTarget?

    var body: some View {
        LazyVStack(alignment: .leading, spacing: 0) {
            switch chip {
            case .all: everything
            case .songs: rows(found.songs)
            case .albums: rows(found.albums)
            case .artists: rows(found.artists)
            case .playlists: rows(found.playlists)
            }
            Color.clear.frame(height: 24)
        }
        .padding(.top, 12)
    }

    @ViewBuilder private var everything: some View {
        let top = bestTopResult
        if let top {
            HomeSectionHeader(title: "Top result").padding(.bottom, 4)
            row(top)
        }
        section("Songs", .songs, found.songs.filter { $0 != top }, limit: 4)
        section("Albums", .albums, found.albums.filter { $0 != top }, limit: 3)
        section("Artists", .artists, found.artists.filter { $0 != top }, limit: 3)
        section("Playlists", .playlists, found.playlists.filter { $0 != top }, limit: 3)
    }

    /// Promotes the top song over an artist/album when the song matches more words of a multi-word query.
    private var bestTopResult: Track? {
        guard let fallback = found.topResult else { return found.songs.first }
        guard let song = found.songs.first else { return fallback }
        let words = query.lowercased().split(whereSeparator: { !$0.isLetter && !$0.isNumber }).map(String.init)
        guard words.count >= 2 else { return fallback }
        let songHay = "\(song.title) \(song.artistLine)".lowercased()
        let fallbackHay = "\(fallback.title) \(fallback.artistLine)".lowercased()
        let songHits = words.filter { songHay.contains($0) }.count
        let fallbackHits = words.filter { fallbackHay.contains($0) }.count
        return songHits > fallbackHits ? song : fallback
    }

    @ViewBuilder private func section(_ title: String, _ target: SearchChip, _ list: [Track], limit: Int) -> some View {
        if !list.isEmpty {
            HomeSectionHeader(title: title, showAll: list.count > limit ? { showAll(target) } : nil)
                .padding(.top, DS.sectionGap - 8).padding(.bottom, 4)
            ForEach(Array(list.prefix(limit).enumerated()), id: \.offset) { _, t in row(t) }
        }
    }

    private func rows(_ list: [Track]) -> some View {
        ForEach(Array(list.enumerated()), id: \.offset) { _, t in row(t) }
    }

    private func row(_ t: Track) -> some View {
        SongLine(
            track: t,
            subtitle: line(t),
            onPlay: {
                remember()
                if let page = t.page { actions.open(page) } else { actions.play([t], at: 0, session: session, player: player) }
            },
            onMore: t.kind == .song ? { more = MoreTarget(track: t) } : nil
        )
        .downloadMenu(t)
    }

    /// "Song • Tame Impala", "Album • Tame Impala", "Artist", "Playlist".
    private func line(_ t: Track) -> String {
        let by = t.artistLine
        switch t.kind {
        case .artist: return "Artist"
        case .album: return by.isEmpty ? "Album" : "Album • \(by)"
        case .playlist: return by.isEmpty ? "Playlist" : "Playlist • \(by)"
        case .song: return by.isEmpty ? "Song" : "Song • \(by)"
        }
    }
}

/// A pasted Spotify link as a result: a card with the list's art, name and size, then its songs. Spotify's songs carry
/// no audio, so a tap looks that song up.
struct SpotifyLinkResult: View {
    let list: SpotifyImport
    let find: (Track) -> Void

    var body: some View {
        LazyVStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 16) {
                Cover(url: list.tracks.first?.cover, px: 300, size: 96, radius: DS.rCard)
                VStack(alignment: .leading, spacing: 4) {
                    Text("Spotify link").font(DS.caption).foregroundStyle(DS.accent)
                    Text(list.name).font(DS.sectionTitle).foregroundStyle(DS.text).lineLimit(2)
                    Text("\(list.tracks.count) songs" + (list.truncated ? " (first 100)" : "")).font(DS.rowSubtitle).foregroundStyle(DS.text2)
                }
                Spacer(minLength: 0)
            }
            .padding(12)
            .background(DS.card, in: RoundedRectangle(cornerRadius: DS.rCard))
            .padding(.horizontal, DS.inset).padding(.top, 8)
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier("search-link-card")
            Text("Tap a song to find it").font(DS.caption).foregroundStyle(DS.text2)
                .padding(.horizontal, DS.inset).padding(.top, 12).padding(.bottom, 4)
            ForEach(Array(list.tracks.enumerated()), id: \.offset) { _, t in
                SongLine(track: t, onPlay: { find(t) }, trailingSymbol: "magnifyingglass")
                    .accessibilityHint("Searches for this song")
            }
            Color.clear.frame(height: 24)
        }
    }
}
