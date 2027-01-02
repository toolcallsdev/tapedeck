"""Synthetic parser shape contract tests ("Changed vs. Empty") for YTM, Spotify, and SourceHealth.

Every upstream parser is verified across three synthetic categories (never recorded from real accounts):
  - mixed: valid items kept while individual malformed/unknown items and bad optional fields are skipped
  - empty: recognized empty shapes return empty cleanly without triggering SchemaChanged
  - changed: renamed keys, wrong container types, missing containers, or malformed JSON raise SchemaChanged,
    immediately mark SourceHealth ok=False / changed=True with "changed: <detail>", and never turn graceful
    user routes into unhandled HTTP 500s.
"""
import json

import pytest
from starlette.testclient import TestClient

from tapedeck import outside, service, spotify, ytm
from tapedeck.health import SchemaChanged, SourceHealth
from tapedeck.server import create_app

OWNER, AGENT = "owner-token-0123456789", "agent-token-0123456789"
H = {"Authorization": f"Bearer {OWNER}"}


def _embed_html(payload: object) -> str:
    return f'<html><script id="__NEXT_DATA__" type="application/json">{json.dumps(payload)}</script></html>'


def _embed_entity(entity: object) -> str:
    return _embed_html({"props": {"pageProps": {"state": {"data": {"entity": entity}}}}})


def _web_search(sections: object) -> dict:
    return {
        "contents": {
            "twoColumnSearchResultsRenderer": {
                "primaryContents": {
                    "sectionListRenderer": {
                        "contents": sections,
                    }
                }
            }
        }
    }


def _video_renderer(vid: str, title: str, *, owner: str = "Velvet Harbor", length: str | None = "3:10",
                    cid: str = "UC1234567890123456789012") -> dict:
    vr: dict = {
        "videoId": vid,
        "title": {"runs": [{"text": title}]},
        "ownerText": {"runs": [{"text": owner, "navigationEndpoint": {"browseEndpoint": {"browseId": cid}}}]},
        "thumbnail": {"thumbnails": [{"url": f"https://i.ytimg.com/vi/{vid}/hqdefault.jpg"}, {"url": 9}]},
    }
    if length is not None:
        vr["lengthText"] = {"simpleText": length}
    return {"videoRenderer": vr}


# ---- 1. SourceHealth changed contract ----------------------------------------------------------------------------
def test_source_health_changed_marks_down_immediately_and_clears_on_recovery():
    h = SourceHealth()
    # Non-ALWAYS_FULL source: a single empty answer does NOT mark ok=False or changed=True.
    h.answered("youtube-search", 0)
    entry = h.snapshot()["youtube-search"]
    assert entry["ok"] is not False and entry["changed"] is False

    # SchemaChanged marks ok=False immediately with "changed: <detail>" and changed=True.
    h.changed("youtube-search", "search rows renamed")
    bad = h.snapshot()["youtube-search"]
    assert bad["ok"] is False
    assert bad["changed"] is True
    assert bad["last_error"] == "changed: search rows renamed"
    assert bad["last_error_at"] is not None

    # Recovery via answered(..., items > 0) clears changed=False and sets ok=True.
    h.answered("youtube-search", 4)
    back = h.snapshot()["youtube-search"]
    assert back["ok"] is True
    assert back["changed"] is False
    assert back["items"] == 4
    assert "changed:" in back["last_error"], "last_error remains readable for post-mortem"


def test_source_health_watch_and_failed_handle_schema_changed():
    h = SourceHealth()
    with pytest.raises(SchemaChanged):
        h.watch("spotify", lambda: (_ for _ in ()).throw(SchemaChanged("spotify-searchTracks", "missing tracksV2")))
    snap = h.snapshot()["spotify"]
    assert snap["ok"] is False and snap["changed"] is True
    assert snap["last_error"] == "changed: spotify-searchTracks: missing tracksV2"

    # failed() given a SchemaChanged delegates to changed() immediately (even on non-ALWAYS_FULL sources).
    h.failed("youtube-artists", SchemaChanged("youtube-artists", "wrong type"))
    art = h.snapshot()["youtube-artists"]
    assert art["ok"] is False and art["changed"] is True
    assert art["last_error"] == "changed: youtube-artists: wrong type"


# ---- 2. YTM Home shelves -----------------------------------------------------------------------------------------
def test_ytm_home_shelves_mixed_empty_and_changed():
    mixed = [
        "junk shelf",
        {"musicFutureShelfRenderer": {}},
        {"title": "Broken", "contents": {"not": "a list"}},
        {
            "title": "Quick picks",
            "contents": [
                "junk row",
                {"musicRowViewModel": {"id": "x1", "title": "Renamed"}},
                {
                    "videoId": "h1000000001",
                    "title": "Home Song",
                    "artists": [{"name": "Velvet Harbor", "id": "UC1"}, "bad", {"name": 7}],
                    "thumbnails": [{"url": "https://lh3.googleusercontent.com/large=w120-h120"}, {"url": 9}],
                    "futureField": {"nested": [1, None]},
                },
                {"videoId": "", "title": "No Id"},
                {"videoId": "h1000000002", "title": "Second Song", "thumbnails": "gone", "artists": 7},
            ],
        },
        {
            "title": "Playlists",
            "contents": [
                {
                    "browseId": "VLPLh2",
                    "title": "Home List",
                    "thumbnails": [{"url": "https://lh3.googleusercontent.com/pl=w120-h120"}, {"url": 9}],
                }
            ],
        },
    ]
    shelves = ytm.parse_home_shelves(mixed)
    assert len(shelves) == 2
    assert [t.video_id for t in shelves[0]["items"]] == ["h1000000001", "h1000000002"]
    assert shelves[0]["items"][0].cover == "https://lh3.googleusercontent.com/large=w544-h544-l90-rj"
    assert shelves[0]["items"][1].cover is None and shelves[0]["items"][1].artists == []
    assert shelves[1]["items"][0].playlist_id == "PLh2"

    # Recognized empty shapes never raise SchemaChanged.
    assert ytm.parse_home_shelves([]) == []
    assert ytm.parse_home_shelves([{"title": "Empty", "contents": []}]) == []
    # Recognized rows filtered out by _home_row (videos) are empty, not schema changed.
    assert ytm.parse_home_shelves([{
        "title": "Videos",
        "contents": [{"videoId": "v1", "title": "Clip", "videoType": "MUSIC_VIDEO_TYPE_OMV"}],
    }]) == []

    # Changed shapes: wrong_type, missing_container / renamed_sections, renamed_rows.
    for bad in (
        None,
        {"shelves": []},
        [{"musicFutureShelfRenderer": {"items": []}}],
        [{"title": "Broken", "contents": {"0": {}}}],
        [{"title": "Renamed", "contents": [{"musicRowViewModel": {"id": "x1"}}]}],
    ):
        with pytest.raises(SchemaChanged):
            ytm.parse_home_shelves(bad)


# ---- 3. YTM Search (songs, all, albums, artists, playlists) ------------------------------------------------------
def test_ytm_search_mixed_empty_and_changed():
    mixed_songs = [
        "junk",
        {"musicRowViewModel": {"id": "x1"}},
        {"videoId": "s1000000001", "title": "First Lamp", "artists": [{"name": "Velvet Harbor"}], "duration": "3:10"},
        {"videoId": "", "title": "No Id"},
        {"videoId": "s1000000002", "title": "Second Lamp", "thumbnails": "gone", "artists": "bad"},
    ]
    songs = ytm.parse_search_songs(mixed_songs, limit=10)
    assert [t.video_id for t in songs] == ["s1000000001", "s1000000002"]
    assert songs[0].duration == 190 and songs[1].cover is None

    assert ytm.parse_search_songs([], limit=10) == []
    # Recognized non-song result row is empty for songs, not schema changed.
    assert ytm.parse_search_songs([{"resultType": "album", "browseId": "MPREb_1", "title": "LP"}], limit=10) == []

    for bad in (None, {"results": []}, [{"musicRowViewModel": {"id": "x1"}}], ["junk"]):
        with pytest.raises(SchemaChanged):
            ytm.parse_search_songs(bad, limit=10)

    # Unfiltered search_all: mixed, empty, changed.
    mixed_all = [
        "junk",
        {"resultType": "song", "videoId": "s1", "title": "Lamp"},
        {"resultType": "album", "browseId": "MPREb_1", "title": "Lamp LP"},
        {"resultType": "artist", "artists": [{"id": "UC1", "name": "Velvet Harbor"}]},
        {"resultType": "playlist", "browseId": "VLPL1", "title": "Lamp Mix"},
        {"musicRowViewModel": {"id": "x1"}},
    ]
    parsed_all = ytm.parse_search_all(mixed_all)
    assert [t.video_id for t in parsed_all["songs"]] == ["s1"]
    assert [t.album_id for t in parsed_all["albums"]] == ["MPREb_1"]
    assert [t.artist_id for t in parsed_all["artists"]] == ["UC1"]
    assert [t.playlist_id for t in parsed_all["playlists"]] == ["PL1"]
    assert ytm.parse_search_all([]) == {"songs": [], "albums": [], "artists": [], "playlists": []}
    for bad in ({"items": []}, [{"renamed": True}]):
        with pytest.raises(SchemaChanged):
            ytm.parse_search_all(bad)

    # Album / artist / playlist filtered searches: empty & changed.
    assert ytm.parse_search_albums([]) == []
    assert ytm.parse_search_artists([]) == []
    assert ytm.parse_search_playlists([]) == []
    for fn in (ytm.parse_search_albums, ytm.parse_search_artists, ytm.parse_search_playlists):
        for bad in ({"items": []}, [{"renamedKey": "x"}]):
            with pytest.raises(SchemaChanged):
                fn(bad)


# ---- 4. YouTube WEB video search ---------------------------------------------------------------------------------
def test_yt_web_video_search_mixed_empty_and_changed():
    mixed = _web_search([
        "junk section",
        {"futureSectionRenderer": {}},
        {"itemSectionRenderer": {"contents": "not a list"}},
        {
            "itemSectionRenderer": {
                "contents": [
                    "junk",
                    {"videoViewModel": {"id": "renamed"}},
                    _video_renderer("live0000001", "Live Stream", length=None),
                    {"videoRenderer": {"videoId": "bad00000001", "lengthText": "not-a-dict", "title": {"runs": [{"text": "X"}]}}},
                    _video_renderer("vid00000001", "Kept Video", owner="Velvet Harbor", length="4:05"),
                ]
            }
        },
    ])
    tracks = ytm._yt_video_tracks(mixed, limit=10)
    assert len(tracks) == 1
    assert tracks[0].video_id == "vid00000001"
    assert tracks[0].title == "Kept Video"
    assert tracks[0].duration == 245
    assert tracks[0].artists == ["Velvet Harbor"]
    assert tracks[0].cover == "https://i.ytimg.com/vi/vid00000001/hqdefault.jpg"

    # Recognized empty shapes: empty sections, empty itemSectionRenderer, messageRenderer, live-only videos.
    assert ytm._yt_video_tracks(_web_search([]), 10) == []
    assert ytm._yt_video_tracks(_web_search([{"itemSectionRenderer": {"contents": []}}]), 10) == []
    assert ytm._yt_video_tracks(_web_search([{"itemSectionRenderer": {"contents": [{"messageRenderer": {"text": {}}}]}}]), 10) == []
    assert ytm._yt_video_tracks(_web_search([{"itemSectionRenderer": {"contents": [_video_renderer("live1", "Live", length=None)]}}]), 10) == []

    # Changed shapes: wrong_type, missing_container, renamed_keys, renamed_sections, renamed_rows.
    for bad in (
        None,
        [],
        {"renamedContents": {}},
        {"contents": {"renamedResultsRenderer": {}}},
        {"contents": {"twoColumnSearchResultsRenderer": {"primaryContents": {"sectionListRenderer": {"contents": {}}}}}},
        _web_search([{"futureSectionRenderer": {"items": []}}]),
        _web_search([{"itemSectionRenderer": {"contents": [{"videoViewModel": {"id": "x1"}}]}}]),
    ):
        with pytest.raises(SchemaChanged):
            ytm._yt_video_tracks(bad, 10)


def test_ytm_search_videos_records_malformed_json_and_schema_change_gracefully(monkeypatch):
    class BadJsonResp:
        status_code = 200

        def json(self):
            raise json.JSONDecodeError("bad", "{", 1)

    class FakeSession:
        def post(self, *a, **kw):
            return BadJsonResp()

    class FallbackApi:
        def search(self, query, filter=None, limit=10):
            return [{"videoId": "fb000000001", "title": "Fallback Video"}]

    monkeypatch.setattr(ytm, "thread_session", lambda *a, **kw: FakeSession())
    y = ytm.YTM(gap=0)
    y.api = FallbackApi()
    got = y.search_videos("lamp", limit=5)
    assert [t.video_id for t in got] == ["fb000000001"]
    snap = y.health.snapshot()["youtube-search"]
    assert snap["ok"] is False and snap["changed"] is True and "malformed JSON" in snap["last_error"]


# ---- 5. YTM Artist, Album, Playlist ------------------------------------------------------------------------------
def test_ytm_artist_album_playlist_mixed_empty_and_changed():
    # Artist: mixed, empty, changed.
    mixed_artist = {
        "name": "Velvet Harbor",
        "thumbnails": "bad",
        "songs": {"results": ["junk", {"renamedRow": 1}, {"videoId": "s1", "title": "Song 1"}]},
        "albums": {"results": []},
    }
    art = ytm.parse_artist(mixed_artist)
    assert art["name"] == "Velvet Harbor" and art["thumbnails"] == []
    assert [r["videoId"] for r in art["songs"]["results"]] == ["s1"]
    assert ytm.parse_artist({"name": "Empty Artist", "songs": {"results": []}})["songs"]["results"] == []

    for bad in (
        None,
        [],
        {},
        {"renamedArtist": "X"},
        {"name": "X", "songs": "not-a-dict"},
        {"name": "X", "songs": {"results": "not-a-list"}},
        {"name": "X", "songs": {"results": [{"musicRowViewModel": {"id": "x1"}}]}},
    ):
        with pytest.raises(SchemaChanged):
            ytm.parse_artist(bad)

    # Album: mixed, empty, unavailable-only, changed.
    mixed_album = {
        "title": "Harbor Lights",
        "thumbnails": "bad",
        "tracks": ["junk", {"renamedRow": 1}, {"videoId": "a1", "title": "Track 1"}],
    }
    alb = ytm.parse_album(mixed_album)
    assert alb["title"] == "Harbor Lights" and [t["videoId"] for t in alb["tracks"]] == ["a1"]
    assert ytm.parse_album({"title": "Empty LP", "tracks": []})["tracks"] == []
    assert ytm.parse_album({"title": "Unavailable LP", "tracks": [{"title": "Gone", "isAvailable": False}]})["tracks"] == []

    for bad in (
        None,
        [],
        {},
        {"renamedAlbum": 1},
        {"title": "LP", "tracks": "not-a-list"},
        {"title": "LP", "tracks": [{"musicRowViewModel": {"id": "x1"}}]},
    ):
        with pytest.raises(SchemaChanged):
            ytm.parse_album(bad)

    # Playlist: mixed, empty, unavailable-only, changed.
    mixed_pl = {
        "title": "Night Drive",
        "tracks": [
            "junk",
            {"musicRowViewModel": {"id": "x1"}},
            {"title": "Gone Song", "isAvailable": False},
            {"videoId": "p1", "title": "Kept Song", "artists": [{"name": "Velvet Harbor"}]},
        ],
    }
    meta, pl_tracks = ytm.parse_playlist(mixed_pl)
    assert meta["title"] == "Night Drive" and [t.video_id for t in pl_tracks] == ["p1"]
    assert ytm.parse_playlist({"title": "Empty", "tracks": []})[1] == []
    assert ytm.parse_playlist({"title": "Gone", "tracks": [{"title": "Unavailable", "isAvailable": False}]})[1] == []

    for bad in (
        None,
        [],
        {},
        {"renamedPlaylist": 1},
        {"title": "PL", "tracks": {"0": {}}},
        {"title": "PL", "tracks": [{"musicRowViewModel": {"id": "x1"}}]},
    ):
        with pytest.raises(SchemaChanged):
            ytm.parse_playlist(bad)


# ---- 6. Spotify embed (__NEXT_DATA__) ----------------------------------------------------------------------------
def test_spotify_embed_mixed_empty_and_changed():
    mixed_html = _embed_entity({
        "type": "playlist",
        "name": "Mixed List",
        "trackList": [
            None,
            "junk",
            {"renamedTitle": "Dropped"},
            {"title": "Bad Dur", "duration": "abc"},
            {"title": "Kept Song", "subtitle": "Velvet Harbor", "uri": "spotify:track:7bxaFZ1O3cHkgLKMsdC3xR", "duration": 185000},
        ],
    })
    name, tracks, truncated = spotify.parse_embed(mixed_html)
    assert (name, truncated) == ("Mixed List", False)
    assert [(t.title, t.artists, t.duration) for t in tracks] == [("Kept Song", ["Velvet Harbor"], 185)]

    # Recognized empty shapes.
    assert spotify.parse_embed(_embed_entity({"type": "playlist", "name": "Empty", "trackList": []})) == ("Empty", [], False)
    assert spotify.parse_embed(_embed_entity({"type": "album", "name": "Empty LP", "trackList": []})) == ("Empty LP", [], False)

    # Changed shapes: missing script, malformed JSON, renamed keys, missing container, wrong type, renamed rows.
    for bad_html in (
        "<html>no next data</html>",
        '<script id="__NEXT_DATA__" type="application/json">{broken json</script>',
        _embed_html({"renamedProps": {}}),
        _embed_html({"props": {"pageProps": {"renamedState": {}}}}),
        _embed_entity({"type": "playlist", "name": "No List", "tracks": []}),
        _embed_entity({"type": "playlist", "name": "Wrong Type", "trackList": {"0": {}}}),
        _embed_entity({"type": "playlist", "name": "Renamed Rows", "trackList": [{"renamedTitle": "X"}]}),
        _embed_entity({"type": "track", "renamedName": "X"}),
        _embed_entity({"type": "unknownType", "name": "Odd", "trackList": []}),
    ):
        with pytest.raises(SchemaChanged):
            spotify.parse_embed(bad_html)


# ---- 7. Spotify pathfinder (searchTracks, searchDesktop, radio) --------------------------------------------------
def test_spotify_pathfinder_search_tracks_mixed_empty_and_changed():
    mixed = {
        "data": {
            "searchV2": {
                "tracksV2": {
                    "items": [
                        None,
                        "junk",
                        {"renamedWrapper": {}},
                        {"item": {"data": {"uri": "spotify:episode:ep1", "name": "Podcast"}}},
                        {
                            "item": {
                                "data": {
                                    "uri": "spotify:track:1111111111111111111111",
                                    "name": "Kept Track",
                                    "duration": {"totalMilliseconds": 200000},
                                    "artists": {"items": [None, "junk", {"uri": "spotify:artist:2222222222222222222222", "profile": {"name": "M83"}}]},
                                    "albumOfTrack": "not-a-dict",
                                }
                            }
                        },
                    ]
                }
            }
        }
    }
    pairs = outside.parse_search_with_artists(mixed)
    assert len(pairs) == 1
    assert pairs[0][0].title == "Kept Track" and pairs[0][0].artists == ["M83"] and pairs[0][0].album is None
    assert pairs[0][1] == "spotify:artist:2222222222222222222222"

    # Recognized empty shapes.
    assert outside.parse_search({"data": {"searchV2": {"tracksV2": {"items": []}}}}) == []
    assert outside.parse_search({
        "data": {"searchV2": {"tracksV2": {"items": [{"item": {"data": {"uri": "spotify:episode:x", "name": "Pod"}}}]}}}
    }) == []

    # Changed shapes.
    for bad in (
        None,
        [],
        {"renamedData": {}},
        {"data": {"renamedSearch": {}}},
        {"data": {"searchV2": {"tracksV3": {"items": []}}}},
        {"data": {"searchV2": {"tracksV2": {"items": {"0": {}}}}}},
        {"data": {"searchV2": {"tracksV2": {"items": [{"renamedRow": {"id": "1"}}]}}}},
    ):
        with pytest.raises(SchemaChanged):
            outside.parse_search(bad)


def test_spotify_pathfinder_search_desktop_mixed_empty_and_changed():
    mixed = {
        "data": {
            "searchV2": {
                "tracksV2": {
                    "items": [
                        "junk",
                        {
                            "item": {
                                "data": {
                                    "uri": "spotify:track:1111111111111111111111",
                                    "name": "Kept Song",
                                    "duration": "bad",
                                    "artists": "bad",
                                }
                            }
                        },
                    ]
                },
                "albumsV2": {
                    "items": [
                        {"renamed": 1},
                        {
                            "data": {
                                "uri": "spotify:album:3333333333333333333333",
                                "name": "Kept Album",
                                "artists": {"items": [None, {"profile": {"name": "M83"}}]},
                                "coverArt": "bad",
                            }
                        },
                    ]
                },
                "artists": {"items": []},
                "playlists": {"items": []},
            }
        }
    }
    res = outside.parse_search_catalog(mixed)
    assert [t.title for t in res["songs"]] == ["Kept Song"]
    assert [t.title for t in res["albums"]] == ["Kept Album"]
    assert res["artists"] == [] and res["playlists"] == []

    # Recognized empty catalog.
    empty = {"data": {"searchV2": {"tracksV2": {"items": []}, "albumsV2": {"items": []}, "artists": {"items": []}, "playlists": {"items": []}}}}
    assert outside.parse_search_catalog(empty) == {"songs": [], "albums": [], "artists": [], "playlists": []}

    # Changed shapes.
    for bad in (
        None,
        [],
        {"renamed": {}},
        {"data": {"searchV2": {"futureV3": {"items": []}}}},
        {"data": {"searchV2": {"tracksV2": "not-a-dict"}}},
        {"data": {"searchV2": {"albumsV2": {"items": "not-a-list"}}}},
        {"data": {"searchV2": {"tracksV2": {"items": [{"renamedRow": 1}]}}}},
    ):
        with pytest.raises(SchemaChanged):
            outside.parse_search_catalog(bad)


def test_spotify_radio_mixed_empty_and_changed():
    assert outside.parse_radio_playlist({"mediaItems": [None, "junk", {"uri": "spotify:playlist:4444444444444444444444"}]}) == "spotify:playlist:4444444444444444444444"
    assert outside.parse_radio_playlist({"mediaItems": []}) is None
    assert outside.parse_radio_playlist({"mediaItems": None}) is None
    for bad in (None, [], {}, {"renamedItems": []}, {"mediaItems": "not-a-list"}, {"mediaItems": [{"renamedUri": "x"}]}):
        with pytest.raises(SchemaChanged):
            outside.parse_radio_playlist(bad)


def test_spotify_radio_malformed_json_records_schema_changed_in_sources_health():
    class BadJsonResp:
        status_code = 200
        ok = True
        text = "{not json"

        def raise_for_status(self):
            pass

        def json(self):
            raise json.JSONDecodeError("bad", "{not json", 1)

    class FakeSession:
        def get(self, url, **kw):
            return BadJsonResp()

        def post(self, url, **kw):
            return BadJsonResp()

    sp = outside.SpotifyRadio(session=FakeSession())
    sp._token = ("tok", 9_999_999_999_000.0)
    sp._hashes["searchTracks"] = "a" * 64
    sp._hashes["searchDesktop"] = "b" * 64

    src = outside.Sources(sources=[sp])
    try:
        # similar() stays graceful (returns {}), and marks spotify changed=True immediately!
        votes = src.similar({"title": "Kill Bill", "artists": ["SZA"]})
        assert votes == {}
        snap = src.health.snapshot()["spotify"]
        assert snap["ok"] is False and snap["changed"] is True
        assert snap["last_error"].startswith("changed:")

        # search_catalog() also records SchemaChanged in health and raises SchemaChanged (caught -> 502 in service.py).
        with pytest.raises(SchemaChanged):
            src.search_catalog("lamp")
        snap2 = src.health.snapshot()["spotify"]
        assert snap2["ok"] is False and snap2["changed"] is True
    finally:
        src.close()


# ---- 8. End-to-end HTTP route gracefulness + /api/status integration ---------------------------------------------
def test_schema_changed_records_health_without_turning_user_routes_into_500s(deck_env, monkeypatch):
    class BrokenYtmApi:
        def get_home(self, limit=6):
            return {"renamedHome": []}

        def search(self, query, filter=None, limit=10):
            return {"renamedSearch": []}

        def get_artist(self, channel_id):
            return {"renamedArtist": []}

        def get_album(self, browse_id):
            return {"renamedAlbum": []}

        def get_playlist(self, playlist_id, limit=100):
            return {"renamedPlaylist": []}

        def get_watch_playlist(self, **kw):
            return {"renamedWatch": []}

    y = ytm.YTM(gap=0)
    y.api = BrokenYtmApi()
    monkeypatch.setattr(service, "_ytm", y)

    class BrokenSpotify:
        name = "spotify"

        def search_catalog(self, query, limit=12):
            return outside.parse_search_catalog({"data": {"searchV2": {"futureOnly": []}}})

        def radio(self, seed_uri):
            return outside.parse_radio_playlist({"renamed": []})

        def similar(self, seed):
            return outside.parse_search({"data": {"renamed": {}}})

        def artist_similar(self, seed):
            return []

    sources = outside.Sources(sources=[BrokenSpotify()])
    monkeypatch.setattr(service, "_outside", sources)

    try:
        with TestClient(create_app({"owner": OWNER, "agent": AGENT}, prewarm=False), raise_server_exceptions=False) as c:
            # Every YTM route stays graceful (never HTTP 500).
            assert c.get("/api/search?q=lamp", headers=H).status_code == 200
            assert c.get("/api/search?q=lamp&kind=all", headers=H).status_code == 200
            assert c.get("/api/artist/UC1234567890123456789012", headers=H).status_code == 200
            assert c.get("/api/album/MPREb_12345", headers=H).status_code == 200
            assert c.get("/api/playlist/PL12345", headers=H).status_code == 200
            assert c.get("/api/radio/aaaaaaaaaaa", headers=H).status_code == 200
            assert y.home() == []

            # Spotify routes map SchemaChanged to 502 (never 500).
            assert c.get("/api/search?q=lamp&source=spotify", headers=H).status_code == 502
            assert c.get("/api/artist/spotify:artist:3333333333333333333333", headers=H).status_code == 502

            # /api/status reports every affected source as ok=False, changed=True, "changed: ...".
            status_sources = {s["name"]: s for s in c.get("/api/status", headers=H).json()["sources"]}
            for name in ("youtube-home", "youtube-search", "youtube-artists", "youtube-albums",
                         "youtube-playlists", "youtube-radio", "spotify"):
                assert status_sources[name]["ok"] is False, name
                assert status_sources[name]["changed"] is True, name
                assert status_sources[name]["last_error"].startswith("changed:"), (name, status_sources[name])
    finally:
        sources.close()


def test_visitor_home_schema_changed_records_health_and_recovers(tmp_path, monkeypatch):
    answers = [
        {"renamedHome": []},
        [{"title": "Song mixes", "contents": [{"title": "A", "videoId": "aaaaaaaaaaa", "artists": []}]}],
    ]

    class Api:
        def __init__(self, **kw):
            self.headers = {ytm.VISITOR_HEADER: "me"}

        def get_home(self, limit):
            return answers.pop(0)

    monkeypatch.setattr(ytm, "YTMusic", Api)
    v = ytm.Visitor(tmp_path / "visitor_id", pace=lambda: None)
    assert v.home() == []
    bad = v.health.snapshot()["youtube-visitor-home"]
    assert bad["ok"] is False and bad["changed"] is True and bad["last_error"].startswith("changed:")

    # Next call recovers cleanly and clears changed=False.
    shelves = v.home()
    assert len(shelves) == 1
    good = v.health.snapshot()["youtube-visitor-home"]
    assert good["ok"] is True and good["changed"] is False


def test_ytm_match_does_not_mutate_cached_track_spotify_id():
    from tapedeck.models import Track

    class FakeApi:
        def __init__(self):
            self.calls = 0

        def search(self, query, filter="songs", limit=10):
            self.calls += 1
            return [{"title": "Moonlight", "videoId": "moonlight01", "artists": [{"name": "Luna"}], "duration": "3:00"}]

    y = ytm.YTM(gap=0.0)
    y.api = FakeApi()
    first = y.match(Track(title="Moonlight", artists=["Luna"], spotify_id="sp-one"))
    second = y.match(Track(title="Moonlight", artists=["Luna"], spotify_id="sp-two"))
    assert first is not None and second is not None
    assert first is not second
    assert first.spotify_id == "sp-one", "second match must not overwrite first match's spotify_id"
    assert second.spotify_id == "sp-two"
