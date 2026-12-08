"""A new listener's first hour: Discover from YouTube Music's public catalog until Genius has plays, and covers
fetched ahead so the first song isn't stuck behind them."""
import random

from starlette.testclient import TestClient

from tapedeck import server, service, ytm
from tapedeck.genius import WARM_UP, build, catalog_rows
from tapedeck.store import Store
from tapedeck.ytm import YTM

THUMB = [{"url": "https://lh3.googleusercontent.com/c=w60-h60"}]


class FakeApi:
    """ytmusicapi's signed-out answers, shaped like the real ones (probed 2026-12-08)."""

    def __init__(self, fail=()):
        self.fail = set(fail)
        self.calls = []

    def _call(self, name, value):
        self.calls.append(name)
        if name in self.fail:
            raise RuntimeError(f"{name} is down")
        return value

    def get_explore(self):
        return self._call("explore", {
            "trending": {"playlist": "VLOLAK5uy_trend", "items": [
                {"title": f"Hit {i}", "videoId": f"hit{i:08d}", "videoType": "MUSIC_VIDEO_TYPE_OMV",
                 "artists": [{"name": f"Star {i}", "id": f"UCstar{i}"}], "thumbnails": THUMB} for i in range(3)] + [
                {"title": "A podcast", "videoId": "podcast0001", "videoType": "MUSIC_VIDEO_TYPE_PODCAST_EPISODE",
                 "artists": [{"name": "Talk", "id": "UCtalk"}], "thumbnails": THUMB}]},
            "new_releases": [{"title": "Fresh", "artists": [{"name": "Newcomer", "id": "UCnew"}],
                              "browseId": "MPREb_fresh", "thumbnails": THUMB}],
        })

    def get_mood_categories(self):
        return self._call("moods", {"Moods & moments": [{"title": "Chill", "params": "pChill"},
                                                         {"title": "Christmas", "params": "pXmas"},
                                                         {"title": "Feel good", "params": "pGood"}]})

    def get_mood_playlists(self, params):
        return self._call(f"mood:{params}", [{"title": f"List {params} {i}", "playlistId": f"RDCLAK5uy_{params}{i}",
                                              "thumbnails": THUMB} for i in range(20)])

    def get_charts(self):
        return self._call("charts", {"videos": [{"title": "Top 100", "playlistId": "PLtop", "thumbnails": THUMB}],
                                     "genres": [{"title": "Top 50 Pop", "playlistId": "PLpop", "thumbnails": THUMB}],
                                     "artists": [{"title": f"Top {i}", "browseId": f"UCtop{i}", "thumbnails": THUMB}
                                                 for i in range(20)]})


def _ytm(api):
    y = YTM(gap=0.0)
    y.api = api  # the real constructor makes no network call until `api` is first used
    return y


def test_catalog_is_trending_new_releases_two_moods_and_charts():
    shelves = _ytm(FakeApi()).catalog()
    assert [s["id"] for s in shelves] == ["catalog-trending", "catalog-new", "catalog-mood-feel-good",
                                          "catalog-mood-chill", "catalog-charts"]
    trending = shelves[0]["items"]
    assert [t.video_id for t in trending] == ["hit00000000", "hit00000001", "hit00000002"]  # no podcast
    assert shelves[1]["items"][0].kind == "album" and shelves[1]["items"][0].album_id == "MPREb_fresh"
    assert shelves[2]["title"] == "Feel good" and len(shelves[2]["items"]) == 12  # a row, not all 20
    charts = shelves[4]["items"]
    assert [t.kind for t in charts[:3]] == ["playlist", "playlist", "artist"] and len(charts) == 12
    assert charts[2].artist_id == "UCtop0" and charts[2].title == "Top 0"


def test_catalog_keeps_what_answered_and_is_cached():
    api = FakeApi(fail={"explore"})
    y = _ytm(api)
    assert next(s["id"] for s in y.catalog()) == "catalog-mood-feel-good"  # explore down: the rest still shows
    n = len(api.calls)
    y.catalog()
    assert len(api.calls) == n  # all from the cache; the failed part waits CATALOG_RETRY before it is asked again
    y._failed_parts["explore"] -= ytm.CATALOG_RETRY + 1
    y.catalog()
    assert api.calls[n:] == ["explore"]


def test_cold_start_leads_with_the_public_catalog(tmp_path, deck_env):
    feed = build(Store(tmp_path / "g.db"), deck_env, set(), random.Random(1), catalog=deck_env.catalog)
    ids = [s["id"] for s in feed["shelves"]]
    assert feed["cold_start"] is True
    assert ids[:3] == ["catalog-trending", "catalog-new", "catalog-mood-chill"]
    assert ids[3:] == ["ytm-0", "ytm-1"]  # YouTube Music's anonymous home follows
    assert feed["shelves"][0]["subtitle"] == "Popular on YouTube Music right now"
    assert feed["shelves"][0]["items"][0]["video_id"] == "trend000000"


def test_catalog_rows_give_way_as_plays_add_up(tmp_path, deck_env):
    assert catalog_rows(0) == 1.0 and catalog_rows(WARM_UP) == 0.0 and 0 < catalog_rows(WARM_UP // 2) < 1
    s = Store(tmp_path / "g.db")
    s.add_event({"video_id": "likedSong01", "title": "Liked", "artists": ["Fav"], "artist_id": "UCfav"}, "finish")
    feed = build(s, deck_env, set(), random.Random(1), catalog=deck_env.catalog)
    ids = [x["id"] for x in feed["shelves"]]
    public = [i for i in ids if i.startswith("catalog-")]
    assert ids[0] == "genius-mix"  # your own shelves come first once there is one play
    assert public and ids.index(public[0]) > ids.index("genius-mix")
    assert feed["shelves"][ids.index(public[0])]["subtitle"] == "From YouTube Music while Genius learns what you like"
    for i in range(WARM_UP):
        s.add_event({"video_id": f"known{i:06d}", "title": f"Known {i}", "artists": ["Fav"]}, "finish")
    feed = build(s, deck_env, set(), random.Random(1), catalog=deck_env.catalog)
    assert not [x for x in feed["shelves"] if x["id"].startswith("catalog-")]


def test_early_skips_do_not_push_the_catalog_away(tmp_path, deck_env):
    s = Store(tmp_path / "g.db")
    for i in range(WARM_UP + 3):  # a new listener skipping through Trending
        s.add_event({"video_id": f"skip{i:07d}", "title": f"Skipped {i}", "artists": ["Someone"]}, "skip")
    feed = build(s, deck_env, set(), random.Random(1), catalog=deck_env.catalog)
    public = [x for x in feed["shelves"] if x["id"].startswith("catalog-")]
    assert feed["cold_start"] is True
    assert [x["id"] for x in public] == ["catalog-trending", "catalog-new", "catalog-mood-chill"]
    assert public[0]["subtitle"] == "Popular on YouTube Music right now"


def test_no_catalog_rows_keeps_the_full_youtube_music_home(tmp_path, deck_env, monkeypatch):
    rows = [{"title": f"Row {i}", "items": [deck_env._t(f"home{i:07d}", f"Home {i}", "Someone")]} for i in range(6)]
    monkeypatch.setattr(deck_env, "home", lambda limit=6: rows)

    def down():
        raise RuntimeError("YouTube Music is down")
    for catalog in (list, down):
        feed = build(Store(tmp_path / "g.db"), deck_env, set(), random.Random(1), catalog=catalog)
        assert [s["title"] for s in feed["shelves"]] == [f"Row {i}" for i in range(6)]


def test_a_song_you_disliked_never_comes_back_through_the_catalog(tmp_path, deck_env):
    s = Store(tmp_path / "g.db")
    s.add_event({"video_id": "trend000000", "title": "Trend 0", "artists": ["Star0"]}, "dislike")
    feed = build(s, deck_env, set(), random.Random(1), catalog=deck_env.catalog)
    assert all(t.get("video_id") != "trend000000" for sh in feed["shelves"] for t in sh["items"])


def test_new_owner_feed_starts_with_trending_and_prefetches_it(deck_env, monkeypatch):
    asked = []
    monkeypatch.setattr(service, "prefetch", lambda ids: asked.extend(ids) or len(ids))
    feed = service.Deck("owner").feed()
    assert feed["shelves"][0]["title"] == "Trending now"
    assert asked[:6] == [f"trend{i:06d}" for i in range(6)]  # the songs a new listener is most likely to tap


def test_a_cover_that_failed_is_not_fetched_again_on_every_feed(deck_env, monkeypatch):
    fetched = []

    class Gone:
        status_code, headers = 404, {"content-type": "text/html"}

        def close(self):
            pass
    monkeypatch.setattr(server, "_fetch_cover", lambda u: fetched.append(u) or Gone())
    monkeypatch.setattr(server, "_covers", server.OrderedDict())
    monkeypatch.setattr(server, "_cover_failed", {})
    feed = {"shelves": [{"items": [{"cover": "https://lh3.googleusercontent.com/gone=w60-h60"}]}]}
    assert server.warm_covers(feed) == 0 and len(fetched) == 1
    server.warm_covers(feed)
    assert len(fetched) == 1  # remembered as failed
    for u in server._cover_failed:
        server._cover_failed[u] -= server.COVER_RETRY + 1
    server.warm_covers(feed)
    assert len(fetched) == 2  # asked again after COVER_RETRY


class _Resp:
    def __init__(self):
        self.status_code, self.headers = 200, {"content-type": "image/jpeg"}

    def iter_content(self, n):
        yield b"jpeg"

    def close(self):
        pass


def test_feed_covers_are_fetched_before_the_browser_asks(deck_env, monkeypatch):
    fetched = []
    monkeypatch.setattr(server, "_fetch_cover", lambda u: fetched.append(u) or _Resp())
    monkeypatch.setattr(server, "_covers", server.OrderedDict())
    feed = {"shelves": [{"items": [{"cover": "https://lh3.googleusercontent.com/warmtest=w60-h60"},
                                   {"cover": "https://lh3.googleusercontent.com/warmtest=w60-h60"},  # the same art twice
                                   {"cover": "https://evil.example/x.jpg"},  # not a host we proxy
                                   {"title": "no art"}]}]}
    assert server.warm_covers(feed) == 1
    assert fetched == ["https://lh3.googleusercontent.com/warmtest=w300-h300-l90-rj"]
    assert server.warm_covers(feed) == 0  # cached: nothing fetched again
    client = TestClient(server.create_app({"owner": "o" * 16, "agent": "a" * 16}, prewarm=False))
    r = client.get("/api/cover", params={"u": "https://lh3.googleusercontent.com/warmtest=w60-h60", "s": server.CARD_PX,
                                         "t": "o" * 16})
    assert r.status_code == 200 and r.content == b"jpeg"
    assert len(fetched) == 1  # the card the web app shows came from the warmed cache

