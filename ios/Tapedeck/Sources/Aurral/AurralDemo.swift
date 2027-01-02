#if DEBUG
import TapeDeckKit
import UIKit

/// Demo mode (`-TapedeckDemo`) for Flows, Bridge and the taste lists: made from the recorded feed's songs. No server is asked.
@MainActor enum AurralDemo {
    /// The feed's songs, each once.
    static func songs(_ session: Session) -> [Track] { songs(session.demoFeed) }

    static func songs(_ feed: Feed?) -> [Track] {
        var seen = Set<String>()
        return (feed?.shelves ?? []).flatMap(\.items).filter { ShelfQueue.playable($0) && $0.cover != nil && seen.insert($0.videoId ?? "").inserted }
    }

    static let templates: [FlowTemplate] = [
        ("discover-weekly", "Discover Weekly", "Picks from your personal recommendations.", FlowMixWeights(discover: 100, library: 0, trending: 0)),
        ("release-radar", "Release Radar", "Fresh tracks from recent releases by your library and top artists.", FlowMixWeights(discover: 0, library: 0, trending: 0, newReleases: 100)),
        ("library-blend", "Library Blend", "Mixes tracks from artists already in your library and listening taste.", FlowMixWeights(discover: 0, library: 100, trending: 0)),
        ("listening-history", "Listening History", "Follows artists similar to what you've been playing recently.", FlowMixWeights(discover: 0, library: 0, trending: 0, artistsTags: 100)),
        ("trending-mix", "Trending Mix", "Pulls from current trending charts, starting with artists that suit you.", FlowMixWeights(discover: 0, library: 0, trending: 100)),
    ].map { FlowTemplate(id: $0.0, name: $0.1, description: $0.2, recipe: FlowRecipe(name: $0.1, template: $0.0, mix: $0.3)) }

    static func flows(_ session: Session) -> [FlowDetail] {
        [flow(session, id: "fl-1", name: "Night Drive",
              recipe: FlowRecipe(name: "Night Drive", mix: FlowMixWeights(discover: 50, library: 0, trending: 0, artistsTags: 30, newReleases: 20),
                                 seedArtists: ["M83", "The Midnight"], includeTags: ["synth-pop", "late night"], skipTags: ["live"],
                                 yearMin: 1980, deeperCuts: true)),
         flow(session, id: "fl-2", name: "Library Blend",
              recipe: FlowRecipe(name: "Library Blend", template: "library-blend", mix: FlowMixWeights(discover: 0, library: 100, trending: 0)))]
    }

    static func flow(_ session: Session, id: String, name: String, recipe: FlowRecipe) -> FlowDetail {
        let all = songs(session)
        let turn = id == "fl-2" ? all.count / 2 : 0
        let list = all.isEmpty ? [] : Array(all[turn...] + all[..<turn])
        let tracks = list.prefix(20).enumerated().map { i, t in
            let reason = switch i % 4 {
            case 0: "Similar to \(list[(i + 1) % list.count].artists.first ?? "your taste")"
            case 1: "New release by \(t.artists.first ?? "an artist you play")"
            case 2: "Matches synth-pop"
            default: "One of your favorites"
            }
            return FlowTrack(track: t, reason: reason)
        }
        return FlowDetail(id: id, name: name, recipe: recipe, tracks: tracks, refreshedAt: Date().timeIntervalSince1970 - 3600)
    }

    static func bridge(_ session: Session, from: Track, to: Track, length: Int, avoid: [String]) -> [Track] {
        let pool = songs(session).filter { $0.videoId != from.videoId && $0.videoId != to.videoId && !avoid.contains($0.videoId ?? "") }
        return [from] + pool.prefix(length - 2) + [to]
    }

    static let exclusions = [TasteExclusion(kind: "track", targetId: "demo-rain"), TasteExclusion(kind: "playlist", targetId: "demo-kids"),
                             TasteExclusion(kind: "track", targetId: "demo-noise")]
    static let blocks = [TasteBlockItem(kind: "artist", key: "The Example Band", label: "The Example Band"),
                         TasteBlockItem(kind: "artist", key: "Sleepy Sounds Orchestra", label: "Sleepy Sounds Orchestra"),
                         TasteBlockItem(kind: "genre", key: "christmas", label: "Christmas")]
    static let names: [String: ListeningPage.Named] = [
        "demo-rain": .init(title: "Rain on a Tin Roof", line: "Sleepy Sounds Orchestra"),
        "demo-kids": .init(title: "Songs for the kids", line: "Playlist \u{2022} 42 songs"),
        "demo-noise": .init(title: "Brown Noise, Ten Hours", line: "Field Recordings"),
    ]

    /// `-TapedeckCover white|yellow|black`: the feed's first song gets a plain cover of that colour, drawn here, to look at
    /// the page colours worst covers give.
    static func plainCover(_ feed: inout Feed) {
        let color: UIColor
        switch DebugLaunch.value("-TapedeckCover") {
        case "white": color = .white
        case "yellow": color = UIColor(red: 0.98, green: 1, blue: 0, alpha: 1)
        case "black": color = .black
        default: return
        }
        guard let url = URL(string: "https://demo.invalid/plain-cover.png"), !feed.shelves.isEmpty,
              let i = feed.shelves[0].items.firstIndex(where: { ShelfQueue.playable($0) }) else { return }
        let image = UIGraphicsImageRenderer(size: CGSize(width: 64, height: 64)).image { c in
            color.setFill()
            c.fill(CGRect(x: 0, y: 0, width: 64, height: 64))
        }
        CoverLoader.shared.keep(image, for: url)
        feed.shelves[0].items[i].cover = url.absoluteString
    }
}
#endif
