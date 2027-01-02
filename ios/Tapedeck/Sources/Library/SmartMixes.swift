import SwiftUI
import TapeDeckKit

/// "Smart mixes" at the top of Your Library: the newest songs, the most played and the liked ones, each a list that
/// keeps itself up to date. Three covers in the row, as wide as three columns of the page.
struct SmartMixShelf: View {
    let mixes: [SmartMix]
    let side: CGFloat
    let open: (SmartMix) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text("Smart mixes").font(DS.font(16, .bold, relativeTo: .headline)).foregroundStyle(DS.text)
                    .accessibilityAddTraits(.isHeader)
                Spacer(minLength: 0)
                Text("Auto-updating").font(DS.caption).foregroundStyle(DS.text2).lineLimit(1)
            }
            HStack(alignment: .top, spacing: DS.inset) {
                ForEach(mixes) { mix in
                    Button { Haptic.selection(); open(mix) } label: {
                        VStack(alignment: .leading, spacing: 8) {
                            LibraryArt(covers: mix.covers, size: side)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(mix.title).font(DS.font(14, .semibold, relativeTo: .subheadline)).foregroundStyle(DS.text).lineLimit(1)
                                    .minimumScaleFactor(0.85)
                                Text(mix.subtitle).font(DS.caption).foregroundStyle(DS.text2).lineLimit(1)
                            }
                        }
                        .frame(width: side, alignment: .leading)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(PressScale(scale: DS.pressMedia))
                    .accessibilityElement(children: .combine)
                    .accessibilityIdentifier("smart-mix-\(mix.id)")
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, DS.inset)
        .padding(.top, 4)
        .padding(.bottom, 20)
    }
}

/// One smart mix, on the playlist page's frame: the four covers, Play and Shuffle, then its songs.
struct SmartMixPage: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    /// nil: the songs it was made of are gone since it was opened.
    let mix: SmartMix?
    let actions: BrowseActions
    let refresh: () async -> Void

    var body: some View {
        let tracks = mix?.tracks ?? []
        let first = tracks.firstIndex(where: ShelfQueue.playable)
        DetailScaffold(look: .tinted, cover: mix?.covers.first, title: mix?.title ?? "", fadeFrom: 288, back: { dismiss() },
                       refresh: refresh, trailing: { EmptyView() }, content: { top in
            if let mix {
                DetailHero(covers: mix.covers, topInset: top, meta: "Smart mix \u{00B7} \(Self.facts(mix))") { DetailTitle(text: mix.title) }
                DetailActions(enabled: first != nil, play: { if let first { play(tracks, first) } },
                              shuffle: { play(tracks.filter(ShelfQueue.playable).shuffled(), 0) })
                Divider().overlay(DS.divider).padding(.leading, 20)
                ForEach(Array(tracks.enumerated()), id: \.offset) { i, t in
                    DetailTrackRow(track: t, lead: .art, sub: t.rowSubtitle) { play(tracks, i) }
                }
            } else {
                DSEmpty(symbol: "music.note.list", title: "Nothing in this mix now", message: "It fills up again as you listen.")
                    .padding(.top, top + 160)
            }
        })
        .environment(actions)
        .playlistActions()
    }

    /// "30 songs, 98 min". The history has no song lengths, so a mix made from it says only how many songs.
    private static func facts(_ mix: SmartMix) -> String {
        mix.tracks.allSatisfy { ($0.duration ?? 0) > 0 } ? DetailText.short(mix.tracks) : mix.subtitle
    }

    private func play(_ tracks: [Track], _ i: Int) {
        actions.play(tracks, at: i, session: session, player: player, context: mix?.title)
    }
}
