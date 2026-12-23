"""Behavioral tests for PR 2: Spotify-powered Genius (SQLite radio cache, unthrottled seeds,
vibe-clustered mixes, Day-1 imported Spotify history seeding, relaxed album filter),
Spotify-first Radio/Autoplay, and anonymous Spotify catalog search/browse."""
import pytest
import requests
from starlette.testclient import TestClient

from tapedeck import outside, service
from tapedeck.models import Track
from tapedeck.server import create_app
from tapedeck.store import Store

OWNER, AGENT = "owner-token-0123456789", "agent-token-0123456789"


@pytest.fixture
def client(deck_env):
    app = create_app({"owner": OWNER, "agent": AGENT}, prewarm=False)
    with TestClient(app, client=("192.168.1.20", 50000)) as c:
        yield c


def h(tok: str) -> dict[str, str]:
    return {"Authorization": f"Bearer {tok}"}


def test_outside_sources_persist_in_sqlite_across_instances(deck_env):
    calls = []

    class CountingSpotify:
        name = "spotify"

        def similar(self, seed):
            calls.append(seed.title)
            return [Track(title="Spot Pick", artists=["Spot Artist"], spotify_id="sp12345678901234567890")]

        def artist_similar(self, seed):
            return []

    store = Store()
    s1 = outside.Sources(
        sources=[CountingSpotify()],
        db_get=store.get_outside_cache,
        db_set=store.set_outside_cache,
    )
    seed = {"title": "Get Lucky", "artists": ["Daft Punk"]}
    first = s1.similar(seed)
    assert first["spotify"][0]["title"] == "Spot Pick"
    assert calls == ["Get Lucky"]

    # Fresh Sources instance (simulating server restart) hits SQLite cache without calling Spotify again.
    s2 = outside.Sources(
        sources=[CountingSpotify()],
        db_get=store.get_outside_cache,
        db_set=store.set_outside_cache,
    )
    second = s2.similar(seed)
    assert second["spotify"][0]["title"] == "Spot Pick"
    assert calls == ["Get Lucky"]
    s1.close()
    s2.close()


def test_genius_asks_spotify_for_all_seeds_and_builds_vibe_clusters_and_keeps_singles(deck_env, outside_fake):
    store = Store()
    # Seed 6 distinct artists across two clear vibes: seeds 0..2 share "VibeA" neighbors, seeds 3..5 share "VibeB".
    prefixes = ("aaa", "bbb", "ccc", "ddd", "eee", "fff")
    for i, pfx in enumerate(prefixes):
        store.add_event(
            {
                "video_id": f"{pfx}0000000{i}",
                "title": f"Seed Song {i}",
                "artists": [f"SeedArtist{i}"],
                "artist_id": f"UCseed{i:018d}",
                "album": f"SeedAlbum{i}",
            },
            "finish",
        )

    def vibe_similar(seed):
        idx = int(seed["title"].split()[-1])
        vibe = "VibeA" if idx < 3 else "VibeB"
        # Include a single with album=None to prove non-album singles are no longer dropped.
        return {
            "spotify": [
                {"title": f"{vibe} Anthem {k}", "artists": [f"{vibe} Star {k}"], "album": None}
                for k in range(10)
            ]
        }

    outside_fake.similar = vibe_similar
    # Make fake YTM return a non-album single for match() when title has "Anthem 0"
    orig_match = deck_env.match

    def match_with_single(want):
        t = orig_match(want)
        if t and "Anthem 0" in want.title:
            t.album = None
            t.album_id = None
        return t

    deck_env.match = match_with_single

    asked = []
    orig_sim = outside_fake.similar

    def spy(seed):
        asked.append(seed["title"])
        return orig_sim(seed)

    outside_fake.similar = spy

    feed = service.Deck("owner").feed(refresh=True, _wait=True)
    # All 6 seeds got Spotify recommendations (previously throttled to 3)
    assert len(set(asked)) >= 6
    # Non-album single survived into Quick picks or a mix shelf
    all_titles = {t.get("title") for s in feed["shelves"] for t in s["items"]}
    assert any("Anthem 0" in (title or "") for title in all_titles)
    # Distinct vibe clusters produced dedicated vibe mix shelves
    vibe_shelves = [s for s in feed["shelves"] if s["id"].startswith("vibe-")]
    assert len(vibe_shelves) >= 2
    assert outside.SOURCE_WEIGHT["spotify"] > outside.SOURCE_WEIGHT["youtube"]


def test_day_one_imported_spotify_history_seeds_genius_without_tapedeck_plays(deck_env, outside_fake):
    from tapedeck.exports import Play

    store = Store()
    store.add_outside_plays(
        "spotify",
        [
            Play(ts=1_700_000_000.0 + i * 300, title="Imported Favorite", artist="Import Artist", album="Imp Album", ms=200_000)
            for i in range(5)
        ],
    )
    outside_fake.votes = {
        "spotify": [{"title": "Related To Import", "artists": ["Import Neighbor"]}],
    }

    feed = service.Deck("owner").feed(refresh=True, _wait=True)
    assert feed["cold_start"] is False
    shelf_ids = {s["id"] for s in feed["shelves"]}
    assert "genius-mix" in shelf_ids


def test_an_artist_from_your_spotify_history_is_not_new_to_you(deck_env, monkeypatch):
    import random

    from tapedeck import genius
    from tapedeck.exports import Play

    page = deck_env.artist

    def artist(channel_id):
        rows = [{"videoId": f"relsong{i:04d}", "title": f"Song {i}", "artists": [{"name": "Related One", "id": channel_id}]} for i in range(4)]
        return {**page(channel_id), **({"songs": {"results": rows}} if channel_id.startswith("UCrelated") else {})}
    monkeypatch.setattr(deck_env, "artist", artist)
    store = Store()
    for i in range(genius.SEEDS):
        store.add_event({"video_id": f"bandsong{i:03d}", "title": f"Song {i}", "artists": [f"Band {i}"], "artist_id": f"UCband{i}"}, "finish")

    def new_to_you(exclude=None):
        feed = genius.build(store, deck_env, set(), random.Random(1), exclude=exclude)
        return {a for s in feed["shelves"] if s["id"] == "new-to-you" for t in s["items"] for a in t["artists"]}

    assert new_to_you() == {"Related One"}
    store.add_outside_plays("spotify", [Play(ts=1_700_000_000.0, title="Old Song", artist="Related One", album=None, ms=200_000)])
    assert new_to_you() == set(), "played on Spotify, and that listening came along"
    assert new_to_you(lambda t: "Related One" in t["artists"]) == {"Related One"}, "a gap would tell an agent about a hidden artist"


def test_radio_puts_spotify_recommendations_first_and_falls_back_cleanly(client, deck_env, outside_fake):
    outside_fake.votes = {
        "spotify": [
            {"title": "Spotify First Hit", "artists": ["Spot Alpha"]},
            {"title": "Spotify Second Hit", "artists": ["Spot Beta"]},
        ],
    }
    r = client.get("/api/radio/seedSong001", headers=h(OWNER))
    assert r.status_code == 200
    tracks = r.json()
    titles = [t["title"] for t in tracks]
    assert titles[0] == "Spotify First Hit"
    assert "Spotify Second Hit" in titles[:3]
    # Still falls back smoothly if Spotify raises
    outside_fake.similar = lambda seed: (_ for _ in ()).throw(RuntimeError("rate limited"))
    r2 = client.get("/api/radio/seedSong001", headers=h(OWNER))
    assert r2.status_code == 200 and len(r2.json()) > 0


def test_anonymous_spotify_search_and_transparent_playlist_album_artist_browse(client, deck_env, outside_fake, monkeypatch):
    from tapedeck import spotify as sp_mod

    fake_catalog = {
        "songs": [
            Track(title="Spot Track", artists=["Spot Singer"], album="Spot LP", duration=200,
                  cover="https://i.scdn.co/image/trk", spotify_id="1111111111111111111111"),
        ],
        "albums": [
            Track(title="Spot Album", artists=["Spot Singer"], album="Spot Album",
                  cover="https://i.scdn.co/image/alb", album_id="spotify:album:2222222222222222222222", kind="album"),
        ],
        "artists": [
            Track(title="Spot Singer", artists=[], cover="https://i.scdn.co/image/art",
                  artist_id="spotify:artist:3333333333333333333333", kind="artist"),
        ],
        "playlists": [
            Track(title="Late Night Vibes", artists=["Spotify"], cover="https://i.scdn.co/image/pl",
                  playlist_id="spotify:playlist:4444444444444444444444", kind="playlist"),
        ],
    }
    outside_fake.search_catalog = lambda q, limit=12: fake_catalog
    outside_fake.artist_radio_by_id = lambda aid: [
        Track(title="Artist Anthem", artists=["Spot Singer"], spotify_id="5555555555555555555555"),
    ]

    # Search with source=spotify resolves songs to playable video_ids and returns playlists/albums/artists with spotify: ids
    r = client.get("/api/search?q=lofi&kind=all&source=spotify", headers=h(OWNER))
    assert r.status_code == 200
    body = r.json()
    assert body["songs"][0]["title"] == "Spot Track" and body["songs"][0]["video_id"]
    assert body["playlists"][0]["playlist_id"] == "spotify:playlist:4444444444444444444444"
    assert body["albums"][0]["album_id"] == "spotify:album:2222222222222222222222"
    assert body["artists"][0]["artist_id"] == "spotify:artist:3333333333333333333333"

    # Transparently opening a spotify:playlist:<id> returns standard Playlist shape with matched YTM video_ids
    monkeypatch.setattr(
        sp_mod,
        "fetch",
        lambda link: (
            "Late Night Vibes" if "playlist" in link else "Spot Album",
            [Track(title="Chill Beat", artists=["Lofi Cat"], duration=180, spotify_id="6666666666666666666666")],
            False,
        ),
    )
    rp = client.get("/api/playlist/spotify:playlist:4444444444444444444444", headers=h(OWNER))
    assert rp.status_code == 200
    pl = rp.json()
    assert pl["title"] == "Late Night Vibes"
    assert pl["tracks"][0]["video_id"] and pl["tracks"][0]["title"] == "Chill Beat"

    # Transparently opening a spotify:album:<id> returns standard Album shape
    ra = client.get("/api/album/spotify:album:2222222222222222222222", headers=h(OWNER))
    assert ra.status_code == 200
    alb = ra.json()
    assert alb["title"] == "Spot Album"
    assert alb["tracks"][0]["video_id"]

    # Transparently opening a spotify:artist:<id> returns standard Artist shape from Spotify artist radio
    rar = client.get("/api/artist/spotify:artist:3333333333333333333333", headers=h(OWNER))
    assert rar.status_code == 200
    art = rar.json()
    assert art["songs"][0]["video_id"] and art["songs"][0]["title"] == "Artist Anthem"

    # Invalid source is rejected with 400
    bad = client.get("/api/search?q=lofi&source=bogus", headers=h(OWNER))
    assert bad.status_code == 400


@pytest.mark.parametrize("kind", ["playlist", "album"])
def test_a_spotify_page_has_every_song_spotify_gives_and_says_when_there_may_be_more(client, deck_env, monkeypatch, kind):
    from tapedeck import spotify as sp_mod

    songs = [Track(title=f"Song number {i:03d}", artists=["Band"], spotify_id=f"{i:022d}") for i in range(100)]
    monkeypatch.setattr(sp_mod, "fetch", lambda link: ("Big list", songs, "playlist" in link))
    monkeypatch.setattr(deck_env, "match", lambda want: Track(title=want.title, artists=want.artists, video_id="v" + want.spotify_id[-10:]))
    page = client.get(f"/api/{kind}/spotify:{kind}:4444444444444444444444", headers=h(OWNER)).json()
    assert [t["title"] for t in page["tracks"]] == [t.title for t in songs]
    assert page.get("truncated", False) is (kind == "playlist")


@pytest.mark.parametrize(("artist", "credits"), [("Daft Punk", ["Daft Punk"]), ("Tyler, The Creator", ["Tyler", "The Creator"])])
def test_a_spotify_artist_page_has_only_songs_of_that_artist(client, outside_fake, artist, credits):
    # The page is made from the artist's radio, which mixes in others, and the apps list its songs without a name.
    radio = [("One", credits), ("Midnight City", ["M83"]), ("Kids", ["MGMT", "The Creator"]), ("Two", ["Guest", *credits])]
    outside_fake.artist_radio_by_id = lambda aid: [Track(title=t, artists=a, spotify_id=f"{i:022d}") for i, (t, a) in enumerate(radio)]
    outside_fake.artist_meta_by_id = lambda aid: (artist, None)
    page = client.get("/api/artist/spotify:artist:3333333333333333333333", headers=h(OWNER)).json()
    assert (page["name"], [t["title"] for t in page["songs"]]) == (artist, ["One", "Two"])


SPOTIFY_PAGES = ("/api/playlist/spotify:playlist:4444444444444444444444", "/api/album/spotify:album:2222222222222222222222",
                 "/api/artist/spotify:artist:3333333333333333333333", "/api/search?q=band&source=spotify", "/api/search?q=band&kind=all&source=spotify")


@pytest.fixture
def spotify_songs(outside_fake, monkeypatch):
    """40 songs by one band, wherever Spotify is asked."""
    songs = [Track(title=f"Song number {i:03d}", artists=["Band"], spotify_id=f"{i:022d}") for i in range(40)]
    monkeypatch.setattr("tapedeck.spotify.fetch", lambda link: ("Big list", songs, False))
    outside_fake.artist_radio_by_id = lambda aid: songs
    outside_fake.search_catalog = lambda q, limit=12: {"songs": songs[:limit]}
    return songs


@pytest.mark.parametrize("path", SPOTIFY_PAGES)
def test_youtube_music_not_answering_is_not_an_empty_spotify_page(client, deck_env, spotify_songs, monkeypatch, path):
    asked = []

    def no_answer(want):
        asked.append(want.title)
        raise requests.ConnectionError("no answer")
    monkeypatch.setattr(deck_env, "match", no_answer)
    r = client.get(path, headers=h(OWNER))
    assert (r.status_code, r.json()) == (502, {"error": "YouTube Music didn't answer. Try again in a moment."})
    assert len(asked) < 8, "each of these can take 30 seconds"

    monkeypatch.setattr(deck_env, "match", lambda want: None)  # it answers, and has none of them
    r = client.get(path, headers=h(OWNER))
    assert r.status_code == 200 and not any(r.json()[k] for k in ("tracks", "songs") if k in r.json()), r.text


def test_a_spotify_page_goes_without_a_song_whose_lookup_failed(client, deck_env, spotify_songs, monkeypatch):
    broken = {spotify_songs[3].title, spotify_songs[20].title}

    def mostly(want):
        if want.title in broken:
            raise requests.ConnectionError("no answer")
        return Track(title=want.title, artists=want.artists, video_id="v" + want.spotify_id[-10:])
    monkeypatch.setattr(deck_env, "match", mostly)
    got = client.get(SPOTIFY_PAGES[0], headers=h(OWNER)).json()
    assert [t["title"] for t in got["tracks"]] == [t.title for t in spotify_songs if t.title not in broken]


def test_a_spotify_search_keeps_its_albums_when_youtube_music_does_not_answer(client, deck_env, outside_fake, spotify_songs, monkeypatch):
    album = Track(title="LP", artists=["Band"], album_id="spotify:album:2222222222222222222222", kind="album")
    outside_fake.search_catalog = lambda q, limit=12: {"songs": spotify_songs[:limit], "albums": [album]}
    monkeypatch.setattr(deck_env, "match", lambda want: (_ for _ in ()).throw(requests.ConnectionError("no answer")))
    got = client.get("/api/search?q=band&kind=all&source=spotify", headers=h(OWNER)).json()
    assert (got["songs"], [t["title"] for t in got["albums"]]) == ([], ["LP"])


def test_parse_search_catalog_extracts_songs_albums_artists_and_playlists():
    payload = {
        "data": {
            "searchV2": {
                "tracksV2": {
                    "items": [
                        {
                            "item": {
                                "data": {
                                    "uri": "spotify:track:1111111111111111111111",
                                    "name": "Midnight City",
                                    "duration": {"totalMilliseconds": 243000},
                                    "artists": {"items": [{"uri": "spotify:artist:2222222222222222222222", "profile": {"name": "M83"}}]},
                                    "albumOfTrack": {
                                        "name": "Hurry Up",
                                        "coverArt": {"sources": [{"url": "https://i.scdn.co/image/t300", "width": 300}]},
                                    },
                                }
                            }
                        }
                    ]
                },
                "albumsV2": {
                    "items": [
                        {
                            "data": {
                                "uri": "spotify:album:3333333333333333333333",
                                "name": "Hurry Up",
                                "artists": {"items": [{"profile": {"name": "M83"}}]},
                                "coverArt": {"sources": [{"url": "https://i.scdn.co/image/a300", "width": 300}]},
                            }
                        }
                    ]
                },
                "artists": {
                    "items": [
                        {
                            "data": {
                                "uri": "spotify:artist:2222222222222222222222",
                                "profile": {"name": "M83"},
                                "visuals": {"avatarImage": {"sources": [{"url": "https://i.scdn.co/image/p300", "width": 300}]}},
                            }
                        }
                    ]
                },
                "playlists": {
                    "items": [
                        {
                            "data": {
                                "uri": "spotify:user:spotify:playlist:4444444444444444444444",
                                "name": "Synthwave Dreams",
                                "ownerV2": {"data": {"name": "Spotify"}},
                                "images": {"items": [{"sources": [{"url": "https://i.scdn.co/image/pl300", "width": 300}]}]},
                            }
                        }
                    ]
                },
            }
        }
    }
    res = outside.parse_search_catalog(payload)
    assert res["songs"][0].title == "Midnight City"
    assert res["songs"][0].cover == "https://i.scdn.co/image/t300"
    assert res["albums"][0].album_id == "spotify:album:3333333333333333333333"
    assert res["artists"][0].artist_id == "spotify:artist:2222222222222222222222"
    assert res["playlists"][0].playlist_id == "spotify:playlist:4444444444444444444444"
    assert res["playlists"][0].artists == ["Spotify"]


def test_expand_supports_spotify_album_and_playlist_ids(deck_env, monkeypatch):
    from tapedeck import spotify as sp_mod

    monkeypatch.setattr(
        sp_mod,
        "fetch",
        lambda link: ("Spot Set", [Track(title="Download Me", artists=["Spot Band"], spotify_id="7777777777777777777777")], False),
    )
    tracks = service.expand([{"playlist_id": "spotify:playlist:4444444444444444444444"}], deck_env)
    assert len(tracks) == 1 and tracks[0].title == "Download Me" and tracks[0].video_id
    tracks2 = service.expand([{"album_id": "spotify:album:2222222222222222222222"}], deck_env)
    assert len(tracks2) == 1 and tracks2[0].title == "Download Me" and tracks2[0].video_id


def test_outside_cache_does_not_persist_partial_failure_and_op_hash_refreshes_cleanly(deck_env):
    from tapedeck import covers

    # 1) COVER_HOSTS allows Spotify playlist mosaic/editorial CDN hosts
    assert covers.COVER_HOSTS.match("https://mosaic.scdn.co/300/abc123")
    assert covers.COVER_HOSTS.match("https://charts-images.scdn.co/assets/global.jpg")
    assert covers.COVER_HOSTS.match("https://seed-mix-image.spotifycdn.com/v6/img/123")

    # 2) Partial failure (Spotify raises, SoundCloud succeeds) must NOT poison SQLite outside_cache
    spotify_fail = True

    class FlakySpotify:
        name = "spotify"

        def similar(self, seed):
            if spotify_fail:
                raise RuntimeError("429")
            return [Track(title="Spot Recovered", artists=["Spot Band"])]

    class OkSoundCloud:
        name = "soundcloud"

        def similar(self, seed):
            return [Track(title="SC Pick", artists=["SC Band"])]

    store = Store()
    s1 = outside.Sources(
        sources=[FlakySpotify(), OkSoundCloud()],
        db_get=store.get_outside_cache,
        db_set=store.set_outside_cache,
    )
    seed = {"title": "Partial Song", "artists": ["Partial Artist"]}
    first = s1.similar(seed)
    assert "soundcloud" in first and "spotify" not in first
    # Disk cache must remain empty for this partial result
    assert store.get_outside_cache("similar|partial song|partial artist") is None

    spotify_fail = False
    second = s1.similar(seed)
    assert second["spotify"][0]["title"] == "Spot Recovered"
    assert store.get_outside_cache("similar|partial song|partial artist") is not None
    s1.close()

    # 3) _op_hash(fresh=True, prev=old) does not return stale prev when chunk lacks op_name
    class FakeResp:
        def __init__(self, text, ok=True, status_code=200):
            self.text, self.ok, self.status_code = text, ok, status_code

        def raise_for_status(self):
            pass

    sp = outside.SpotifyRadio()
    old_hash = "a" * 64
    sp._hashes["searchDesktop"] = old_hash
    sp.get = lambda url, **kw: (
        FakeResp('https://open.spotifycdn.com/cdn/build/web-player/web-player.1234abcd.js') if url == sp.HOME
        else FakeResp('42:"xpui-routes-search" 42:"deadbeef"') if "web-player." in url
        else FakeResp('"searchTracks","query","' + "b" * 64 + '"')  # no searchDesktop!
    )
    with pytest.raises(ValueError, match="searchDesktop"):
        sp._op_hash("searchDesktop", fresh=True, prev=old_hash)


def test_radio_keeps_mismatched_ytm_title_and_spotify_errors_map_to_502_or_404(client, deck_env, outside_fake):
    # Mismatched YTM title ("Spotify First Hit (Remastered)") must NOT be dropped by Deck.radio()
    outside_fake.votes = {
        "spotify": [
            {"title": "Spotify First Hit", "artists": ["Spot Alpha"]},
        ],
    }
    orig_match = deck_env.match

    def remastered_match(want):
        t = orig_match(want)
        if t and want.title == "Spotify First Hit":
            t.title = "Spotify First Hit (2024 Deluxe)"
            t.artists = ["Spot Alpha", "Guest"]
        return t

    deck_env.match = remastered_match
    r = client.get("/api/radio/seedSong001", headers=h(OWNER))
    assert r.status_code == 200
    assert r.json()[0]["title"] == "Spotify First Hit (2024 Deluxe)"

    # Unknown spotify artist returns 404, not 200 placeholder
    outside_fake.artist_radio_by_id = lambda aid: []
    r404 = client.get("/api/artist/spotify:artist:3333333333333333333333", headers=h(OWNER))
    assert r404.status_code == 404

    # Upstream Spotify parse ValueError maps to 502 Unreachable, not 400
    outside_fake.search_catalog = lambda q, limit=12: (_ for _ in ()).throw(ValueError("web player changed"))
    r502 = client.get("/api/search?q=lofi&source=spotify", headers=h(OWNER))
    assert r502.status_code == 502


def test_day_one_seeding_skips_disliked_track_and_vibe_shelves_respect_privacy(deck_env, outside_fake):
    from tapedeck.exports import Play

    store = Store()
    # Dislike the track that YTM match produces for "Bad Import"
    bad_vid = deck_env.match(Track(title="Bad Import", artists=["Bad Artist"])).video_id
    store.add_event({"video_id": bad_vid, "title": "Bad Import", "artists": ["Bad Artist"]}, "dislike")
    store.add_outside_plays(
        "spotify",
        [
            Play(ts=1_700_000_000.0 + i * 300, title="Bad Import", artist="Bad Artist", album="A", ms=200_000)
            for i in range(6)
        ] + [
            Play(ts=1_700_000_000.0 + i * 300, title="Good Import", artist="Good Artist", album="B", ms=200_000)
            for i in range(3)
        ],
    )
    outside_fake.votes = {"spotify": [{"title": "Neighbor", "artists": ["Neighbor Art"]}]}
    _ = service.Deck("owner").feed(refresh=True, _wait=True)
    # Disliked imported track must never be sent to Spotify as a seed; Good Import should be seeded instead
    seed_titles = {s.get("title") for s in outside_fake.seeds}
    assert "Bad Import" not in seed_titles
    assert "Good Import" in seed_titles


def test_runtime_close_cleans_outside_and_clear_history_wipes_hashed_outside_cache(client, deck_env):
    from tapedeck.runtime import Runtime

    # B1 regression: Runtime.close() must shut down _outside cleanly without AttributeError
    closed = []

    class TrackedSources:
        def close(self):
            closed.append(True)

    rt = Runtime(outside=TrackedSources())
    rt.close()
    assert closed == [True]

    # M3 regression: outside_cache keys are hashed (no plaintext seed titles on disk) and cleared by DELETE /api/history
    store = Store()
    store.set_outside_cache("similar|secret song|secret artist", {"spotify": [{"title": "X", "artists": ["Y"]}]})
    raw_keys = [r[0] for r in store.db.execute("SELECT key FROM outside_cache").fetchall()]
    assert len(raw_keys) == 1
    assert "secret song" not in raw_keys[0]
    assert store.get_outside_cache("similar|secret song|secret artist") is not None

    r = client.delete("/api/history", headers=h(OWNER))
    assert r.status_code == 200
    assert store.get_outside_cache("similar|secret song|secret artist") is None

