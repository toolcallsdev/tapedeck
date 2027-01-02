import XCTest
@testable import TapeDeckKit

/// The Flow and taste models against what the server really answers: recorded from `create_app` on an invented account.
final class AurralServerShapeTests: XCTestCase {
    private func decode<T: Decodable>(_ json: String, as: T.Type = T.self) throws -> T {
        try Client.decoder.decode(T.self, from: Data(json.utf8))
    }

    private static let updated = #"""
{"id": "fl-c20568fb74e4", "name": "Night Drive", "template": "trending-mix", "enabled": true, "size": 30, "mix": {"discover": 50.0, "library": 0.0, "trending": 0.0, "artists_tags": 30.0, "new_releases": 20.0, "favorites": 0.0}, "seed_artists": ["M83"], "include_tags": ["synth-pop"], "skip_tags": ["live"], "year_min": 1980, "year_max": null, "deeper_cuts": true, "exclude_from_taste": true, "schedule": {"days": [5], "hour": 0}, "last_refreshed": 1798892349.280664, "created_at": 1798892349.279915, "updated_at": 1798892349.283819, "tracks": [{"title": "Trend Song 0", "artists": ["Blocked Artist"], "duration": 210, "album": "Blocked Artist Album", "video_id": "trend000000", "album_id": "MPREb_trend", "spotify_id": null, "kind": "song", "cover": "https://lh3.googleusercontent.com/x=w60-h60", "artist_id": null, "playlist_id": null, "source": "trending", "reason": "Trending this week", "position": 0, "owned": false, "liked": false}], "track_count": 6}
"""#
    private static let list = #"""
{"flows": [{"id": "fl-c20568fb74e4", "name": "Night Drive", "template": "trending-mix", "enabled": true, "size": 30, "mix": {"discover": 50.0, "library": 0.0, "trending": 0.0, "artists_tags": 30.0, "new_releases": 20.0, "favorites": 0.0}, "seed_artists": ["M83"], "include_tags": ["synth-pop"], "skip_tags": ["live"], "year_min": 1980, "year_max": null, "deeper_cuts": true, "exclude_from_taste": true, "schedule": {"days": [5], "hour": 0}, "last_refreshed": 1798892349.280664, "created_at": 1798892349.279915, "updated_at": 1798892349.283819, "track_count": 6, "covers": ["https://lh3.googleusercontent.com/x=w60-h60"]}], "templates": [{"id": "discover-weekly", "name": "Discover Weekly", "description": "Picks from your personal recommendations.", "size": 30, "mix": {"discover": 100.0, "library": 0.0, "trending": 0.0, "artists_tags": 0.0, "new_releases": 0.0, "favorites": 0.0}, "schedule": {"days": [1], "hour": 0}}]}
"""#
    private static let saved = #"""
{"playlist_id": "td-669024d90932", "name": "Kept", "count": 6}
"""#
    private static let exclusions = #"""
{"exclusions": [{"kind": "track", "target_id": "aaaaaaaaaaa", "created_at": 1798892349.291314}]}
"""#
    private static let blocklist = #"""
{"items": [{"kind": "artist", "key": "sigurros", "label": "Sigur Rós", "created_at": 1798892349.29404}]}
"""#

    private let recipe = FlowRecipe(name: "Night Drive", template: "trending-mix", size: 30,
                                    mix: FlowMixWeights(discover: 50, library: 0, trending: 0, artistsTags: 30, newReleases: 20),
                                    seedArtists: ["M83"], includeTags: ["synth-pop"], skipTags: ["live"],
                                    yearMin: 1980, deeperCuts: true, excludeFromTaste: true)

    func testAFlowsRecipeIsReadFromTheFlatAnswer() throws {
        let flow: FlowDetail = try decode(Self.updated)
        XCTAssertEqual(flow.recipe, recipe)
        XCTAssertNotNil(flow.refreshedAt)
        XCTAssertEqual(flow.tracks.first?.reason, "Trending this week")
        XCTAssertEqual(flow.covers.count, 1)
    }

    func testTheListHasCountsCoversAndTemplates() throws {
        let answer: FlowsResponse = try decode(Self.list)
        let row = try XCTUnwrap(answer.flows.first)
        XCTAssertEqual(row.count, 6)
        XCTAssertEqual(row.covers.count, 1)
        XCTAssertEqual(row.recipe, recipe)
        let template = try XCTUnwrap(answer.templates.first)
        XCTAssertEqual(template.recipe.template, "discover-weekly")
        XCTAssertEqual(template.recipe.mix, FlowMixWeights(discover: 100, library: 0, trending: 0))
    }

    /// Every field by the name `normalize_flow_config` reads, and a year taken away as null, not left out.
    func testARecipeIsSentByTheServersNames() throws {
        let data = try Client.encoder.encode(recipe)
        let sent = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        XCTAssertEqual(Set(sent.keys), ["name", "template", "size", "mix", "seed_artists", "include_tags", "skip_tags",
                                        "year_min", "year_max", "deeper_cuts", "exclude_from_taste"])
        XCTAssertTrue(sent["year_max"] is NSNull)
        XCTAssertEqual(sent["seed_artists"] as? [String], ["M83"])
        let mix = try XCTUnwrap(sent["mix"] as? [String: Double])
        XCTAssertEqual(mix, ["discover": 50, "library": 0, "trending": 0, "artists_tags": 30, "new_releases": 20, "favorites": 0])
    }

    func testASavedFlowNamesItsPlaylist() throws {
        let saved: NewPlaylist = try decode(Self.saved)
        XCTAssertTrue(saved.id.hasPrefix("td-"))
        XCTAssertEqual(saved.name, "Kept")
        let made: NewPlaylist = try decode(#"{"id":"td-1","name":"Mine"}"#)
        XCTAssertEqual(made.id, "td-1")
    }

    func testTasteRowsKeepWhenTheyWereAdded() throws {
        struct Out: Decodable { var exclusions: [TasteExclusion] }
        struct Blocked: Decodable { var items: [TasteBlockItem] }
        let out: Out = try decode(Self.exclusions), blocked: Blocked = try decode(Self.blocklist)
        XCTAssertEqual(out.exclusions.first?.targetId, "aaaaaaaaaaa")
        XCTAssertNotNil(out.exclusions.first?.created)
        XCTAssertEqual(blocked.items.first?.label, "Sigur R\u{F3}s")
        XCTAssertNotNil(blocked.items.first?.created)
    }

    func testHomeDropsWhatIsUnwantedAndTheShelvesItEmpties() throws {
        let feed: Feed = try decode(#"""
        {"generated":1,"shelves":[{"id":"a","title":"A","items":[{"title":"One","artists":["X"],"video_id":"1"}]},
        {"id":"b","title":"B","items":[{"title":"Two","artists":["Y"],"video_id":"2"},{"title":"X","kind":"artist"}]}],
        "start_with_song":[{"title":"One","artists":["X"],"video_id":"1"},{"title":"Two","artists":["Y"],"video_id":"2"}]}
        """#)
        let left = feed.without(where: { $0.artists.contains("X") || $0.title == "X" })
        XCTAssertEqual(left.shelves.map(\.id), ["b"])
        XCTAssertEqual(left.shelves.first?.items.map(\.title), ["Two"])
        XCTAssertEqual(left.startWithSong.map(\.title), ["Two"])
    }

    func testPercentAndPicksTheSame() {
        let mix = FlowMixWeights(discover: 30, library: 10, trending: 0)
        XCTAssertEqual(mix.percent(\.discover), 75)
        XCTAssertEqual(mix.percent(\.trending), 0)
        XCTAssertEqual(FlowMixWeights(discover: 0, library: 0, trending: 0).percent(\.discover), 0)
        var renamed = recipe
        renamed.name = "Other"; renamed.excludeFromTaste = false
        XCTAssertTrue(renamed.picksTheSame(as: recipe))
        renamed.deeperCuts = false
        XCTAssertFalse(renamed.picksTheSame(as: recipe))
    }
}
