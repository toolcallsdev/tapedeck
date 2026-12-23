"""Hardening & concurrency TDD seam tests for http_pool, match, ytm, outside, lyrics, genius."""
import threading
import time

import pytest
import requests

# ---- Slice 1: http_pool (TTLCache, thread_session, fetch_limited) -------------------------------------------


def test_ttl_cache_evicts_expired_before_lru():
    from tapedeck.http_pool import TTLCache

    now = [100.0]
    cache = TTLCache(max_size=3, clock=lambda: now[0])
    cache.set("short", "s", ttl=10)
    cache.set("keep1", "k1", ttl=100)
    cache.set("keep2", "k2", ttl=100)

    # Touch keep1 so keep2 is the oldest live entry; expire "short"
    now[0] = 120.0
    assert cache.get("keep1", 100) == "k1"

    # Adding "new1" must evict expired "short", preserving live LRU "keep2"
    cache.set("new1", "n1", ttl=100)
    assert cache.get("short", 10) is None
    assert cache.get("keep2", 100) == "k2"
    assert cache.get("keep1", 100) == "k1"
    assert cache.get("new1", 100) == "n1"

    # Now all 3 are live; touch keep2 & new1 so keep1 is LRU -> inserting "new2" evicts keep1
    assert cache.get("keep2", 100) == "k2"
    assert cache.get("new1", 100) == "n1"
    cache.set("new2", "n2", ttl=100)
    assert cache.get("keep1", 100) is None
    assert cache.get("keep2", 100) == "k2"
    assert cache.get("new1", 100) == "n1"
    assert cache.get("new2", 100) == "n2"


def test_ttl_cache_singleflight_coalesces_concurrent_misses():
    from tapedeck.http_pool import TTLCache

    cache = TTLCache(max_size=10)
    started = threading.Event()
    release = threading.Event()
    calls = []

    def loader():
        calls.append(1)
        started.set()
        release.wait(5)
        return ["shared"]

    results = []
    errors = []

    def worker():
        try:
            results.append(cache.get_or_load("k", 60, loader, copy=list))
        except BaseException as e:  # noqa: BLE001
            errors.append(e)

    threads = [threading.Thread(target=worker) for _ in range(4)]
    for t in threads:
        t.start()
    assert started.wait(5)
    time.sleep(0.05)  # let the other 3 threads park on the in-flight event
    release.set()
    for t in threads:
        t.join(5)

    assert errors == []
    assert len(calls) == 1
    assert results == [["shared"]] * 4
    # Copy isolates callers from mutating the cached value
    results[0].append("mutated")
    assert cache.get("k", 60) == ["shared"]


def test_ttl_cache_singleflight_waiter_retries_if_leader_raises():
    from tapedeck.http_pool import TTLCache

    cache = TTLCache(max_size=10)
    first_entered = threading.Event()
    allow_fail = threading.Event()
    attempts = []

    def loader():
        n = len(attempts) + 1
        attempts.append(n)
        if n == 1:
            first_entered.set()
            allow_fail.wait(5)
            raise RuntimeError("transient upstream blip")
        return "recovered"

    outcomes = []

    def worker():
        try:
            outcomes.append(("ok", cache.get_or_load("k", 60, loader)))
        except RuntimeError as e:
            outcomes.append(("err", str(e)))

    t1 = threading.Thread(target=worker)
    t1.start()
    assert first_entered.wait(5)
    t2 = threading.Thread(target=worker)
    t2.start()
    time.sleep(0.05)  # t2 is now parked waiting on t1's in-flight event
    allow_fail.set()
    t1.join(5)
    t2.join(5)

    assert len(attempts) == 2
    assert sorted(outcomes) == [("err", "transient upstream blip"), ("ok", "recovered")]
    assert cache.get("k", 60) == "recovered"


def test_ttl_cache_cache_if_and_pop_and_clear():
    from tapedeck.http_pool import TTLCache

    cache = TTLCache(max_size=10)
    calls = 0

    def loader():
        nonlocal calls
        calls += 1
        return None if calls == 1 else {"v": calls}

    assert cache.get_or_load("x", 60, loader, cache_if=lambda v: v is not None) is None
    assert "x" not in cache
    assert cache.get_or_load("x", 60, loader, cache_if=lambda v: v is not None) == {"v": 2}
    assert cache.pop("x") == {"v": 2}
    assert cache.pop("x", "missing") == "missing"
    cache.set("y", 1, ttl=60)
    cache.clear()
    assert len(cache) == 0


def test_thread_session_is_per_thread_pooled_and_cookieless():
    from requests.cookies import extract_cookies_to_jar

    from tapedeck.http_pool import thread_session

    s1 = thread_session("unit_test_cookieless", cookies=False, pool_maxsize=16, headers={"X-Pool": "a"})
    assert thread_session("unit_test_cookieless", cookies=False, pool_maxsize=16) is s1
    assert s1.headers["X-Pool"] == "a"
    assert s1.get_adapter("https://example.com")._pool_maxsize == 16

    # Cookie jar refuses Set-Cookie extraction when cookies=False, accepts when cookies=True
    class FakeMsg:
        def get_all(self, name, failobj=None):
            return ["sid=secret; Path=/"] if name.lower() == "set-cookie" else failobj

    class FakeRaw:
        _original_response = type("O", (), {"msg": FakeMsg()})()

    req = requests.Request("GET", "https://example.com/").prepare()
    extract_cookies_to_jar(s1.cookies, req, FakeRaw())
    assert len(s1.cookies) == 0

    s_with_cookies = thread_session("unit_test_cookieless", cookies=True, pool_maxsize=16)
    extract_cookies_to_jar(s_with_cookies.cookies, req, FakeRaw())
    assert len(s_with_cookies.cookies) == 1

    other = []

    def in_other_thread():
        other.append(thread_session("unit_test_cookieless", cookies=False, pool_maxsize=16))

    t = threading.Thread(target=in_other_thread)
    t.start()
    t.join(5)
    assert other[0] is not s1


def test_fetch_limited_enforces_max_bytes_and_closes_response():
    from tapedeck.http_pool import fetch_limited

    class FakeResp:
        def __init__(self, chunks, headers=None, status_code=200):
            self._chunks = chunks
            self.headers = headers or {}
            self.status_code = status_code
            self.closed = False
            self.iterated = 0

        def iter_content(self, chunk_size=65536):
            for ch in self._chunks:
                self.iterated += 1
                yield ch

        def close(self):
            self.closed = True

    class FakeSess:
        def __init__(self, resp):
            self.resp = resp
            self.seen = None

        def get(self, url, **kwargs):
            self.seen = (url, kwargs)
            return self.resp

    # Within limit
    r_ok = FakeResp([b"hello ", b"world"])
    s_ok = FakeSess(r_ok)
    got = fetch_limited(s_ok, "https://example.com/ok", max_bytes=32, timeout=(3, 7))
    assert got.content == b"hello world"
    assert r_ok.closed is True
    assert s_ok.seen[1]["stream"] is True and s_ok.seen[1]["timeout"] == (3, 7)

    # Rejected upfront via Content-Length
    r_cl = FakeResp([b"x" * 100], headers={"Content-Length": "100"})
    with pytest.raises(ValueError, match="bytes"):
        fetch_limited(FakeSess(r_cl), "https://example.com/big", max_bytes=32)
    assert r_cl.closed is True and r_cl.iterated == 0

    # Rejected mid-stream without Content-Length
    r_stream = FakeResp([b"a" * 20, b"b" * 20, b"c" * 20])
    with pytest.raises(ValueError, match="bytes"):
        fetch_limited(FakeSess(r_stream), "https://example.com/stream", max_bytes=32)
    assert r_stream.closed is True and r_stream.iterated == 2


# ---- Slice 2: match.py (song_key with variants, CREDIT tightening, band names, ARTIST_GATE) ----------------


def test_match_song_key_preserves_variants_and_exposes_clean_title():
    from tapedeck.match import clean_title, song_key
    from tapedeck.models import Track

    assert clean_title("goosebumps (Official Video)") == "goosebumps"
    assert clean_title("Song (Audio Bullys Remix)") == "Song (Audio Bullys Remix)"

    vocals = {"title": "Tala Al Badru (Vocals Only)", "artists": ["Maher Zain"]}
    music = {"title": "Tala Al Badru (With Music)", "artists": ["Maher Zain"]}
    assert song_key(vocals) != song_key(music)

    live = {"title": "Wonderwall (Live)", "artists": ["Oasis"]}
    acoustic = {"title": "Wonderwall (Acoustic)", "artists": ["Oasis"]}
    assert song_key(live) != song_key(acoustic)

    vid = {"title": "Wonderwall (Official Video)", "artists": ["Oasis"]}
    studio = {"title": "Wonderwall", "artists": ["Oasis"]}
    assert song_key(vid) == song_key(studio)

    # Track dataclass + album-level variant agrees with title-level variant
    t_title = Track(title="Song (Vocals Only)", artists=["A"])
    t_album = Track(title="Song", artists=["A"], album="Song (Vocals Only)")
    assert song_key(t_title) == song_key(t_album)


def test_match_does_not_strip_bare_with_or_from_title_phrases():
    from tapedeck.match import score
    from tapedeck.models import Track

    def T(title, artist, dur=200):
        return Track(title=title, artists=[artist], duration=dur)

    assert score(T("Time (With You)", "A"), T("Time", "A")) == 0
    assert score(T("Time (With You)", "A"), T("Time (With Me)", "A")) == 0
    assert score(T("Far (From Home)", "A"), T("Far", "A")) == 0
    assert score(
        Track("Slime You Out (with SZA)", ["Drake", "SZA"], 200),
        Track("Slime You Out", ["Drake", "SZA"], 200),
    ) >= 0.9


def test_match_handles_ampersand_comma_bands_and_empty_want_artists():
    from tapedeck.match import score
    from tapedeck.models import Track

    def T(title, artist, dur=200):
        return Track(title=title, artists=[artist], duration=dur)

    assert score(T("Sound of Silence", "Simon & Garfunkel", 185), T("Sound of Silence", "Simon", 185)) < 0.8
    assert score(T("Earfquake", "Tyler, The Creator", 190), T("Earfquake", "Tyler The Creator", 198)) >= 0.8
    assert score(T("Earfquake", "Tyler, The Creator", 190), T("Earfquake", "Tyler", 190)) < 0.8
    assert score(T("September", "Earth, Wind & Fire", 215), T("September", "Earth", 215)) < 0.8
    assert score(Track("Song", [], 200), Track("Song", ["Wrong Artist"], 200)) == 0


# ---- Slice 3: ytm.py (P0 as_mobile isolation, P1 Visitor, P2 watch1/errors/guards/match/caches) ------------


def test_ytm_concurrent_lyrics_never_corrupts_web_api_context(monkeypatch):
    from contextlib import contextmanager

    from tapedeck import ytm

    search_clients = []
    overlap_entered = threading.Barrier(2, timeout=5)

    class FakeYTMusic:
        def __init__(self, proxies=None, requests_session=None):
            self.context = {"context": {"client": {"clientName": "WEB_REMIX", "clientVersion": "1.0"}}}
            self.lyrics_calls = 0

        @contextmanager
        def as_mobile(self):
            saved = self.context["context"]["client"].copy()
            self.context["context"]["client"].update({"clientName": "ANDROID_MUSIC", "clientVersion": "7.21.50"})
            try:
                yield
            finally:
                self.context["context"]["client"] = saved

        def get_watch_playlist(self, videoId=None, limit=1, **kw):
            return {"lyrics": f"MPLYt_{videoId}", "tracks": [{"videoId": videoId, "title": "S"}]}

        def get_lyrics(self, bid, timestamps=False):
            self.lyrics_calls += 1
            if timestamps:
                with self.as_mobile():
                    time.sleep(0.05)
                    return {"lyrics": "line 1\nline 2", "source": "YTM", "hasTimestamps": False}
            return {"lyrics": "line 1\nline 2", "source": "YTM", "hasTimestamps": False}

        def search(self, query, **kw):
            search_clients.append(self.context["context"]["client"]["clientName"])
            return []

    # 1) Default lazy creation via _ytmusic: dedicated mobile lyrics API keeps web self.api untouched
    monkeypatch.setattr(ytm, "YTMusic", FakeYTMusic)
    y = ytm.YTM(gap=0.0)
    _ = y.api  # force web api creation

    def run_lyrics(vid):
        return y.lyrics(vid)

    def run_search():
        time.sleep(0.01)
        y.search("test")

    t1 = threading.Thread(target=run_lyrics, args=("vidAAAAAAAA",))
    t2 = threading.Thread(target=run_lyrics, args=("vidBBBBBBBB",))
    t3 = threading.Thread(target=run_search)
    for t in (t1, t2, t3):
        t.start()
    for t in (t1, t2, t3):
        t.join(5)

    assert y.api.context["context"]["client"]["clientName"] == "WEB_REMIX"
    assert y.api.lyrics_calls == 0  # web API never ran get_lyrics
    assert search_clients == ["WEB_REMIX"]

    # 2) Direct y.api = fake injection: serialized under _lyrics_lock so overlapping lyrics cannot stick ANDROID_MUSIC
    class StickyFake(FakeYTMusic):
        def get_lyrics(self, bid, timestamps=False):
            if timestamps:
                with self.as_mobile():
                    time.sleep(0.05)
                    return {"lyrics": "ok", "source": "YTM", "hasTimestamps": False}
            return {"lyrics": "ok", "source": "YTM", "hasTimestamps": False}

    y2 = ytm.YTM(gap=0.0)
    y2.api = StickyFake()
    a = threading.Thread(target=y2.lyrics, args=("vidCCCCCCCC",))
    b = threading.Thread(target=y2.lyrics, args=("vidDDDDDDDD",))
    a.start()
    b.start()
    a.join(5)
    b.join(5)
    assert y2.api.context["context"]["client"]["clientName"] == "WEB_REMIX"

    # 3) Explicit barrier proof that lyrics() and search() run concurrently without sharing context
    class BarrierFake(FakeYTMusic):
        def get_lyrics(self, bid, timestamps=False):
            with self.as_mobile():
                overlap_entered.wait()
                return {"lyrics": "ok", "source": "YTM", "hasTimestamps": False}

        def search(self, query, **kw):
            overlap_entered.wait()
            search_clients.append(self.context["context"]["client"]["clientName"])
            return []

    search_clients.clear()
    monkeypatch.setattr(ytm, "YTMusic", BarrierFake)
    y3 = ytm.YTM(gap=0.0)
    t_lyr = threading.Thread(target=y3.lyrics, args=("vidEEEEEEEE",))
    t_srch = threading.Thread(target=y3.search, args=("concurrent",))
    t_lyr.start()
    t_srch.start()
    t_lyr.join(5)
    t_srch.join(5)
    assert search_clients == ["WEB_REMIX"]
    assert y3.api.context["context"]["client"]["clientName"] == "WEB_REMIX"


def test_visitor_with_saved_id_skips_network_and_caches_home_by_limit(tmp_path, monkeypatch):
    import functools

    from tapedeck import ytm

    home_limits = []

    class NoGetYTMusic:
        def __init__(self, proxies=None, requests_session=None):
            pass

        @functools.cached_property
        def base_headers(self):
            raise AssertionError("Visitor.__init__ must not trigger base_headers network GET when saved id exists")

        @property
        def headers(self):
            return self.base_headers

        def get_home(self, limit=6):
            home_limits.append(limit)
            return [{"title": f"Row {limit}", "contents": [{"videoId": f"v{limit:010d}", "title": "Song"}]}]

    monkeypatch.setattr(ytm, "YTMusic", NoGetYTMusic)
    path = tmp_path / "visitor_id"
    path.write_text("saved-visitor-abc")

    v = ytm.Visitor(path, pace=lambda: None)
    assert v.api.headers[ytm.VISITOR_HEADER] == "saved-visitor-abc"
    r2 = v.home(limit=2)
    r6 = v.home(limit=6)
    r2_again = v.home(limit=2)
    assert home_limits == [2, 6]
    assert r2[0]["title"] == "Row 2" and r6[0]["title"] == "Row 6" and r2_again[0]["title"] == "Row 2"


def test_ytm_watch1_shared_between_lyrics_and_song_row_and_paces_get_lyrics():
    from tapedeck.ytm import YTM

    watch_calls = []
    lyrics_calls = []
    pace_calls = []

    class FakeApi:
        def get_watch_playlist(self, videoId=None, limit=1, **kw):
            watch_calls.append((videoId, limit))
            return {
                "lyrics": "MPLYt_abc",
                "tracks": [{"videoId": videoId, "title": "Shared Song", "artists": [{"name": "Artist"}]}],
            }

        def get_lyrics(self, bid, timestamps=False):
            lyrics_calls.append((bid, timestamps))
            return {"lyrics": "line 1\nline 2", "source": "Source: Musixmatch", "hasTimestamps": False}

    y = YTM(gap=0.0)
    y.api = FakeApi()
    real_pace = y._pace

    def track_pace():
        pace_calls.append(1)
        real_pace()

    y._pace = track_pace

    lyr = y.lyrics("vid12345678")
    row = y.song_row("vid12345678")
    assert lyr and lyr["source"] == "Musixmatch"
    assert row["title"] == "Shared Song"
    assert watch_calls == [("vid12345678", 1)]  # single round-trip shared by lyrics() and song_row()
    assert lyrics_calls == [("MPLYt_abc", True)]
    assert len(pace_calls) == 2  # once for watch1, once for get_lyrics; zero for cached song_row


def test_ytm_song_row_propagates_upstream_errors_and_never_caches_empty():
    from ytmusicapi.exceptions import YTMusicServerError

    from tapedeck.ytm import YTM

    class TimeoutApi:
        def get_watch_playlist(self, **kw):
            raise requests.Timeout("timed out")

    y1 = YTM(gap=0.0)
    y1.api = TimeoutApi()
    with pytest.raises(requests.Timeout):
        y1.song_row("vid12345678")

    class ServerErrApi:
        def get_watch_playlist(self, **kw):
            raise YTMusicServerError("Server returned HTTP 503: Service Unavailable")

    y2 = YTM(gap=0.0)
    y2.api = ServerErrApi()
    with pytest.raises(YTMusicServerError):
        y2.song_row("vid12345678")

    class FlakyEmptyApi:
        def __init__(self):
            self.n = 0

        def get_watch_playlist(self, videoId=None, **kw):
            self.n += 1
            if self.n == 1:
                return {"tracks": []}
            return {"tracks": [{"videoId": videoId, "title": "Recovered", "artists": [{"name": "A"}]}]}

    y3 = YTM(gap=0.0)
    y3.api = FlakyEmptyApi()
    with pytest.raises(LookupError):
        y3.song_row("vid12345678")
    assert y3.song_row("vid12345678")["title"] == "Recovered"


def test_ytm_guards_malformed_payloads():
    from tapedeck.models import Track
    from tapedeck.ytm import YTM, _item, _track

    class PartialApi:
        def get_album(self, bid):
            return {"title": "Partial", "tracks": [{"videoId": "v1"}], "artists": [{}]}

        def get_explore(self):
            return {
                "trending": {"items": [{"videoId": "v1", "videoType": "MUSIC_VIDEO_TYPE_OMV"}]},
                "new_releases": [{"browseId": "MPREb_notitle"}],
            }

        def get_mood_categories(self):
            return {"Moods & moments": [{"title": "Chill"}]}  # missing "params"

        def get_charts(self):
            return {"videos": [{"playlistId": "PLnotitle"}]}

    y = YTM(gap=0.0)
    y.api = PartialApi()
    assert _track({"videoId": "v1"}).title == ""
    assert _item({"browseId": "MPREb_notitle"}) is None
    assert _item({"playlistId": "PLnotitle"}) is None
    assert len(y.album_tracks("MPREb_1")) == 1
    assert isinstance(y.catalog(), list)
    m = y.meta(Track(title="My Song", artists=["A"], video_id="other", album_id="MPREb_1"))
    assert m["album"] == "Partial" and m["album_artist"] == "A"


def test_ytm_song_version_pacing_and_match_dedup_and_comma_artists():
    from tapedeck.models import Track
    from tapedeck.ytm import YTM

    queries = []
    paces = []

    class FakeApi:
        def search(self, query, **kw):
            queries.append(query)
            return []

    y = YTM(gap=0.0)
    y.api = FakeApi()
    y._pace = lambda: paces.append(1)

    # Empty title makes 0 paced calls
    assert y.song_version({"video_id": "vEmpty00001", "title": "", "artists": ["A"]}) is None
    assert paces == []

    # Clean title + artist skips case-only duplicate search and does not double-pace song_version
    assert y.song_version({"video_id": "vClean00001", "title": "Loser", "artists": ["Tame Impala"]}) is None
    assert queries == ["Tame Impala Loser"]
    assert len(paces) == 1

    # Comma-containing artist names stay intact on fallback query
    queries.clear()
    y.match(Track(title="Earfquake (Official Video)", artists=["Tyler, The Creator"]))
    assert queries == ["Tyler, The Creator Earfquake (Official Video)", "Tyler, The Creator earfquake"]

    queries.clear()
    y.match(Track(title="September (Radio Edit)", artists=["Earth, Wind & Fire"]))
    assert queries == ["Earth, Wind & Fire September (Radio Edit)", "Earth, Wind & Fire september"]

    # Missing video_id does not collide in cache across distinct songs
    queries.clear()
    y.song_version({"title": "Song Alpha", "artists": ["Artist A"]})
    y.song_version({"title": "Song Beta", "artists": ["Artist B"]})
    assert queries == ["Artist A Song Alpha", "Artist B Song Beta"]


def test_ytm_search_cache_isolated_from_metadata_cache():
    from tapedeck.ytm import YTM

    artist_calls = 0

    class CountingApi:
        def get_artist(self, cid):
            nonlocal artist_calls
            artist_calls += 1
            return {"name": "Keep Me"}

        def search(self, query, **kw):
            return []

    y = YTM(gap=0.0)
    y.api = CountingApi()
    assert y.artist("UCkeep")["name"] == "Keep Me"
    for i in range(550):
        y.search(f"bulk query {i}")
    assert y.artist("UCkeep")["name"] == "Keep Me"
    assert artist_calls == 1  # bulk searches never evicted metadata cache


# ---- Slice 4: outside.py (per-thread sessions, singleflight hash/cid, 401 retry, no _lead_artist, isolation) -


def test_outside_uses_per_thread_sessions():
    from tapedeck import outside

    sp = outside.SpotifyRadio()
    sc = outside.SoundCloudRelated()
    main_sp, main_sc = sp.s, sc.s
    assert main_sp is not main_sc

    other = []

    def worker():
        other.append((sp.s, sc.s))

    t = threading.Thread(target=worker)
    t.start()
    t.join(5)
    assert other[0][0] is not main_sp
    assert other[0][1] is not main_sc


def test_spotify_radio_singleflight_hash_401_radio_retry_none_artists_and_no_lead_artist_state():
    import json

    from tapedeck import outside
    from tapedeck.models import Track

    home_fetches = []
    token_fetches = []
    hash_val = "a" * 64
    embed_html = (
        '<script id="__NEXT_DATA__" type="application/json">'
        + json.dumps({
            "props": {
                "pageProps": {
                    "state": {
                        "data": {
                            "entity": {
                                "type": "playlist",
                                "name": "Radio",
                                "trackList": [
                                    {"title": "Rec 1", "subtitle": "Pal A", "duration": 200000, "uri": "spotify:track:rec1111111111111111111"},
                                ],
                            }
                        }
                    }
                }
            }
        })
        + "</script>"
    )

    class Resp:
        def __init__(self, status_code=200, text="", json_data=None):
            self.status_code = status_code
            self.ok = 200 <= status_code < 400
            self.text = text
            self._json = json_data

        def json(self):
            return self._json

        def raise_for_status(self):
            if not self.ok:
                raise requests.HTTPError(f"HTTP {self.status_code}", response=self)

    class FakeSession:
        def __init__(self):
            self.lock = threading.Lock()
            self.radio_calls = 0

        def get(self, url, headers=None, **kw):
            if url == outside.SpotifyRadio.HOME:
                with self.lock:
                    home_fetches.append(1)
                time.sleep(0.05)
                return Resp(200, f'<script src="{outside.SpotifyRadio.CDN}web-player.1234abcd.js"></script>')
            if "web-player.1234abcd.js" in url:
                return Resp(200, '42:"xpui-routes-search",42:"deadbeef"')
            if "xpui-routes-search.deadbeef.js" in url:
                return Resp(200, f'"searchTracks","query","{hash_val}"')
            if url == outside.SpotifyRadio.EMBED:
                with self.lock:
                    token_fetches.append(1)
                    n = len(token_fetches)
                exp = int((time.time() + 3600) * 1000)
                return Resp(200, f'{{"accessToken":"tok-{n}","accessTokenExpirationTimestampMs":{exp}}}')
            if "seed_to_playlist" in url:
                with self.lock:
                    self.radio_calls += 1
                    auth = (headers or {}).get("Authorization", "")
                if auth == "Bearer tok-1":
                    return Resp(401, "expired")
                return Resp(200, json_data={"mediaItems": [{"uri": "spotify:playlist:pl11111111111111111111"}]})
            if "/embed/playlist/" in url:
                return Resp(200, embed_html)
            raise AssertionError(f"Unexpected GET {url}")

        def post(self, url, **kw):
            return Resp(200, json_data={
                "data": {"searchV2": {"tracksV2": {"items": [{"item": {"data": {
                    "uri": "spotify:track:seed111111111111111111",
                    "name": "Seed Song",
                    "artists": {"items": [None, {"uri": "spotify:artist:art1111111111111111111", "profile": {"name": "Lead"}}]},
                    "albumOfTrack": {"name": "Alb"},
                    "duration": {"totalMilliseconds": 200000},
                }}}]}}}
            })

    sp = outside.SpotifyRadio(session=FakeSession())
    assert not hasattr(sp, "_lead_artist")

    # 1) Single-flight search_hash across 4 concurrent callers
    hashes = []
    threads = [threading.Thread(target=lambda: hashes.append(sp.search_hash())) for _ in range(4)]
    for t in threads:
        t.start()
    for t in threads:
        t.join(5)
    assert hashes == [hash_val] * 4
    assert len(home_fetches) == 1

    # 2) parse_search tolerates None in artists.items
    parsed = outside.parse_search({
        "data": {"searchV2": {"tracksV2": {"items": [{"item": {"data": {
            "uri": "spotify:track:7AzlLxHn24DxjgQX73F9fU",
            "name": "Safe",
            "artists": {"items": [None, {"profile": {"name": "Artist"}}]},
        }}}]}}}
    })
    assert len(parsed) == 1 and parsed[0].artists == ["Artist"]

    # 3) artist_similar works without _lead_artist state AND radio() retries 401 with refreshed token
    recs = sp.artist_similar(Track(title="Seed Song", artists=["Lead"], duration=200))
    assert len(recs) == 1 and recs[0].title == "Rec 1"
    assert len(token_fetches) == 2


def test_soundcloud_client_id_singleflight_and_raise_for_status():
    from tapedeck import outside

    home_fetches = []
    old_cid = "OldClientId0000000000000000"
    new_cid = "NewClientId1111111111111111"

    class Resp:
        def __init__(self, status_code=200, text="", json_data=None):
            self.status_code = status_code
            self.ok = 200 <= status_code < 400
            self.text = text
            self._json = json_data

        def json(self):
            return self._json

        def raise_for_status(self):
            if not self.ok:
                raise requests.HTTPError(f"HTTP {self.status_code}", response=self)

    class FakeSession:
        def __init__(self, fail_home=False):
            self.lock = threading.Lock()
            self.fail_home = fail_home

        def get(self, url, params=None, **kw):
            if url == outside.SoundCloudRelated.HOME:
                with self.lock:
                    home_fetches.append(1)
                if self.fail_home:
                    return Resp(503, "down")
                time.sleep(0.05)
                return Resp(200, '<script src="https://a-v2.sndcdn.com/assets/app.js"></script>')
            if "sndcdn.com/assets/app.js" in url:
                return Resp(200, f'client_id:"{new_cid}"')
            if (params or {}).get("client_id") == old_cid:
                return Resp(403, "rotated")
            if (params or {}).get("client_id") == new_cid:
                return Resp(200, json_data={"collection": [{"id": 1}]})
            return Resp(403, "bad")

    sc = outside.SoundCloudRelated(session=FakeSession())
    sc._cid = old_cid
    barrier = threading.Barrier(4, timeout=5)
    results = []

    def call_api():
        barrier.wait()
        results.append(sc._api("/tracks/1/related"))

    threads = [threading.Thread(target=call_api) for _ in range(4)]
    for t in threads:
        t.start()
    for t in threads:
        t.join(5)
    assert len(results) == 4 and all(r == {"collection": [{"id": 1}]} for r in results)
    assert len(home_fetches) == 1  # single-flight refresh across 4 concurrent 403s

    # HOME 503 raises HTTPError (not ValueError)
    sc_down = outside.SoundCloudRelated(session=FakeSession(fail_home=True))
    with pytest.raises(requests.HTTPError):
        sc_down.client_id(fresh=True)


def test_sources_isolates_soundcloud_stalls_from_spotify():
    from tapedeck import outside
    from tapedeck.models import Track

    release = threading.Event()

    class FastSpotify:
        name = "spotify"

        def similar(self, seed):
            return [Track(title="Spotify Pick", artists=["B"])]

    class StuckSoundCloud:
        name = "soundcloud"

        def similar(self, seed):
            release.wait(2.0)
            return []

    src = outside.Sources([FastSpotify(), StuckSoundCloud()], budget=0.15)
    try:
        for i in range(8):
            res = src.similar({"title": f"Seed {i}", "artists": ["A"]})
            assert "spotify" in res
        t0 = time.monotonic()
        ninth = src.similar({"title": "Seed 9", "artists": ["A"]})
        elapsed = time.monotonic() - t0
        assert ninth.get("spotify") and ninth["spotify"][0]["title"] == "Spotify Pick"
        assert elapsed < 0.8
    finally:
        release.set()


# ---- Slice 5: lyrics.py (bad JSON / non-list / ytm.song guards, loose q= validation, TTLCache + thread_session)


def test_lyrics_preserves_plain_ytm_on_bad_lrclib_json_non_list_and_song_error(monkeypatch):
    from tapedeck import lyrics
    from tapedeck.http_pool import thread_session
    from tapedeck.models import Track, Unreachable

    lyrics._cache.clear()
    song = Track(title="Paper Lanterns", artists=["The Example Band"], duration=214, video_id="ExmpleVid01")
    plain_text = "line 1\nline 2\nline 3\nline 4"

    class PlainYTM:
        def __init__(self, song_err=None, has_plain=True):
            self.song_err = song_err
            self.has_plain = has_plain

        def lyrics(self, vid):
            if not self.has_plain:
                return None
            return {"synced": False, "source": "YouTube Music", "lines": lyrics.plain(plain_text)}

        def song(self, vid):
            if self.song_err:
                raise self.song_err
            return song

    class BadJsonResp:
        status_code = 200

        def json(self):
            raise requests.exceptions.JSONDecodeError("Expecting value", "<html>", 0)

    class DictJsonResp:
        status_code = 200

        def json(self):
            return {"error": "unexpected object"}

    sess = thread_session("lrclib", cookies=False)

    # 1) Invalid JSON from LRCLIB preserves plain YTM lyrics and does not cache
    monkeypatch.setattr(sess, "get", lambda *a, **k: BadJsonResp())
    monkeypatch.setattr(requests, "get", lambda *a, **k: BadJsonResp())
    got = lyrics.find(PlainYTM(), "ExmpleVid01")
    assert got and got["source"] == "YouTube Music" and got["lines"][0]["text"] == "line 1"
    assert "ExmpleVid01" not in lyrics._cache

    # 2) Non-list JSON from LRCLIB preserves plain YTM lyrics and does not cache
    monkeypatch.setattr(sess, "get", lambda *a, **k: DictJsonResp())
    monkeypatch.setattr(requests, "get", lambda *a, **k: DictJsonResp())
    got2 = lyrics.find(PlainYTM(), "ExmpleVid01")
    assert got2 and got2["source"] == "YouTube Music"
    assert "ExmpleVid01" not in lyrics._cache

    # 3) ytm.song() LookupError after plain YTM lyrics preserves plain YTM lyrics
    got3 = lyrics.find(PlainYTM(song_err=LookupError("missing")), "ExmpleVid01")
    assert got3 and got3["source"] == "YouTube Music"
    assert "ExmpleVid01" not in lyrics._cache

    # 4) ytm.song() upstream timeout when no YTM lyrics raises Unreachable (502, not 404)
    with pytest.raises(Unreachable):
        lyrics.find(PlainYTM(song_err=requests.Timeout("slow"), has_plain=False), "ExmpleVid01")


def test_lyrics_rejects_unrelated_loose_q_match_and_accepts_matching_loose_q(monkeypatch):
    from tapedeck import lyrics
    from tapedeck.models import Track

    lyrics._cache.clear()
    song = Track(title="Paper Lanterns", artists=["The Example Band"], duration=214, video_id="ExmpleVid02")
    timed_lrc = "\n".join(f"[00:{i:02d}.00] line {i}" for i in range(6))

    class PlainYTM:
        def lyrics(self, vid):
            return {"synced": False, "source": "YouTube Music", "lines": lyrics.plain("real 1\nreal 2\nreal 3\nreal 4")}

        def song(self, vid):
            return song

    # Loose q= returns an unrelated track with identical duration -> MUST be rejected!
    def fake_unrelated(params):
        if "track_name" in params:
            return []
        return [{"trackName": "Completely Unrelated", "artistName": "Wrong Singer", "duration": 214, "syncedLyrics": timed_lrc}]

    monkeypatch.setattr(lyrics, "_lrclib_search", fake_unrelated)
    got = lyrics.find(PlainYTM(), "ExmpleVid02")
    assert got["synced"] is False and got["source"] == "YouTube Music"

    # Loose q= returns a real match -> accepted as synced=True
    lyrics._cache.clear()

    def fake_matching(params):
        if "track_name" in params:
            return []
        return [{"trackName": "Paper Lanterns", "artistName": "The Example Band", "duration": 213, "syncedLyrics": timed_lrc}]

    monkeypatch.setattr(lyrics, "_lrclib_search", fake_matching)
    got2 = lyrics.find(PlainYTM(), "ExmpleVid02")
    assert got2["synced"] is True and got2["source"] == "LRCLIB"


def test_lyrics_uses_ttl_cache_monotonic_and_thread_session(monkeypatch):
    from tapedeck import lyrics
    from tapedeck.http_pool import TTLCache, thread_session
    from tapedeck.models import Track

    assert isinstance(lyrics._cache, TTLCache)
    lyrics._cache.clear()

    used_session = []

    class OkResp:
        status_code = 200

        def json(self):
            return []

    sess = thread_session("lrclib", cookies=False)

    def fake_get(url, **kw):
        used_session.append(url)
        return OkResp()

    monkeypatch.setattr(sess, "get", fake_get)

    calls = 0

    class CountingYTM:
        def lyrics(self, vid):
            nonlocal calls
            calls += 1
            return {"synced": False, "source": "YouTube Music", "lines": lyrics.plain("a\nb\nc\nd")}

        def song(self, vid):
            return Track(title="Paper Lanterns", artists=["The Example Band"], duration=214, video_id=vid)

    y = CountingYTM()
    lyrics.find(y, "ExmpleVid03")
    assert len(used_session) == 2  # both field and loose search went through thread_session("lrclib")
    assert calls == 1
    lyrics.find(y, "ExmpleVid03")
    assert calls == 1  # cached

    base = lyrics.time.monotonic()
    monkeypatch.setattr(lyrics.time, "monotonic", lambda: base + lyrics.TTL_UNTIMED + 10)
    lyrics.find(y, "ExmpleVid03")
    assert calls == 2  # expired via monotonic clock


# ---- Slice 6: genius.py (variant song_key, recent scoring, outside overlap/dedup/deadline, orbit/mark/seeds) -


def test_genius_song_key_delegates_to_match_and_preserves_variants():
    from tapedeck import genius, match

    assert genius._song_key is match.song_key
    assert genius.clean_title is match.clean_title
    assert genius._song_key({"title": "Song (Vocals Only)", "artists": ["A"]}) != genius._song_key(
        {"title": "Song (With Music)", "artists": ["A"]}
    )


def test_genius_recent_because_you_played_tracks_are_scored_by_ranker(tmp_path, monkeypatch):
    import random

    from tapedeck import genius
    from tapedeck.models import Track
    from tapedeck.store import Store

    # Mid-afternoon: around 5:00 and 18:00 the older plays fall into another part of the day, which has a row of its own.
    now = time.mktime((2026, 12, 22, 15, 0, 0, 0, 0, -1))
    monkeypatch.setattr(time, "time", lambda: now)
    s = Store(tmp_path / "g.db")
    base_ts = time.time() - 500
    # 7 higher-scoring older songs + 1 most recent song R with lower score (excluded from pick_seeds)
    for i in range(7):
        t = {"video_id": f"seedOld{i:04d}", "title": f"Old {i}", "artists": [f"OldArt{i}"],
             "artist_id": f"UCold{i}", "album": f"Alb{i}"}
        for _ in range(5):
            s.add_event(t, "finish", ts=base_ts + i)
        s.add_event(t, "like", ts=base_ts + i)
    recent_track = {"video_id": "recentSeed1", "title": "Recent One", "artists": ["RecArt"],
                    "artist_id": "UCrec", "album": "RecAlb"}
    s.add_event(recent_track, "play", ts=time.time())
    # Give HighAff high affinity and BadArt heavy skips
    for _ in range(4):
        s.add_event({"video_id": "affSong0001", "title": "Aff", "artists": ["HighAff"], "album": "A"}, "finish", ts=base_ts)
    for j in range(5):
        s.add_event({"video_id": f"badSkip{j:04d}", "title": f"Skip{j}", "artists": ["BadArt"]}, "skip", ts=base_ts)

    class CustomYTM:
        def radio(self, vid, limit=25):
            if vid == "recentSeed1":
                # BadArt first in raw radio, HighAff second; ranker MUST put HighAff ahead of BadArt!
                return [
                    Track("Skipped Artist Track", ["BadArt"], video_id="recBad00001", album="AlbB"),
                    Track("Loved Artist Track", ["HighAff"], video_id="recGood0001", album="AlbG"),
                ]
            # High-consensus tracks from OldArt0..OldArt6 fill Quick picks (20 exploit + 5 explore),
            # keeping recentSeed1's tracks free for the because-recentSeed1 shelf.
            consensus = [
                Track(f"Consensus {k}", [f"OldArt{k % 7}"], video_id=f"consen{k:05d}", album="AlbC")
                for k in range(21)
            ]
            explore = [Track(f"Other {vid[:3]} {k}", [f"Other{k}"], video_id=f"{vid[:5]}x{k:05d}", album="AlbO") for k in range(2)]
            return consensus + explore

        def artist(self, cid):
            return {"name": cid}

        def home(self, limit=6):
            return []

    # Force pick_seeds to exclude recentSeed1 by ensuring score is smaller than the 7 top songs (pool=12, n=6)
    feed = genius.build(s, CustomYTM(), set(), random.Random(1), shown={"recBad00001": 5.0})
    because = next((sh for sh in feed["shelves"] if sh["id"] == "because-recentSeed1"), None)
    assert because is not None
    vids = [t["video_id"] for t in because["items"]]
    assert vids.index("recGood0001") < vids.index("recBad00001")


def test_genius_pick_seeds_deduplicates_lead_artist_before_slicing():
    import random

    from tapedeck.genius import pick_seeds

    scores = {}
    # 12 high-scoring tracks from ONE album by Artist A
    for i in range(12):
        scores[f"a{i:010d}"] = {"score": 20.0 - i * 0.5, "track": {"video_id": f"a{i:010d}", "title": f"A{i}", "artists": ["Artist A"]}}
    # 5 tracks by Artists B-F with lower scores
    for j, name in enumerate(("Artist B", "Artist C", "Artist D", "Artist E", "Artist F")):
        scores[f"b{j:010d}"] = {"score": 3.0 - j * 0.1, "track": {"video_id": f"b{j:010d}", "title": f"B{j}", "artists": [name]}}

    seeds = pick_seeds(scores, random.Random(1), n=6, pool=12)
    assert len(seeds) == 6
    assert len({s["track"]["artists"][0] for s in seeds}) == 6


def test_genius_pick_seeds_reaches_every_song_liked_as_much_as_the_others():
    """Imported likes all score the same: the first lines of the export must not be the only favourites there are."""
    import random

    from tapedeck.genius import pick_seeds

    scores = {f"l{i:010d}": {"score": 2.0, "track": {"title": f"L{i}", "artists": [f"Artist {i}"]}} for i in range(60)}
    scores["p0000000000"] = {"score": 3.3, "track": {"title": "Played", "artists": ["Played Artist"]}}
    pools = [{s["track"]["artists"][0] for s in pick_seeds(scores, random.Random(i), n=12, pool=12)} for i in range(50)]
    assert len(set.union(*pools)) > 50
    assert all("Played Artist" in p for p in pools), "a higher score still comes first"


def test_genius_outside_overlap_skips_known_updates_by_key_and_enforces_deadline(tmp_path):
    import random

    from tapedeck import genius
    from tapedeck.models import Track
    from tapedeck.store import Store

    s = Store(tmp_path / "g.db")
    for i in range(3):
        t = {"video_id": f"seedSong{i:03d}", "title": f"Seed {i}", "artists": [f"Art{i}"], "album": "Alb"}
        s.add_event(t, "finish")
    # Already known song that outside providers also recommend
    s.add_event({"video_id": "knownSong01", "title": "Already Known", "artists": ["KnownArt"], "album": "Alb"}, "finish")

    resolved_titles = []

    class SlowRadioYTM:
        def radio(self, vid, limit=25):
            time.sleep(0.06)
            return [Track(f"Rad {vid} {k}", ["RadArt"], video_id=f"{vid[:5]}r{k:05d}", album="Alb") for k in range(3)]

        def artist(self, cid):
            return {"name": cid}

        def home(self, limit=6):
            return []

    def slow_outside(seed):
        time.sleep(0.06)
        return {
            "spotify": [
                {"title": "Already Known", "artists": ["KnownArt"]},
                {"title": "Shared Fresh", "artists": ["FreshArt"]},
            ],
            "soundcloud": [
                {"title": "Shared Fresh", "artists": ["FreshArt"]},  # MUST hit by_key from spotify, not re-resolve!
            ],
        }

    def resolve(t):
        resolved_titles.append(t["title"])
        return {"video_id": "resFresh001", "title": t["title"], "artists": t["artists"], "album": "Alb"}

    t0 = time.monotonic()
    genius.build(s, SlowRadioYTM(), set(), random.Random(1), outside=slow_outside, resolve=resolve)
    elapsed = time.monotonic() - t0

    assert "Already Known" not in resolved_titles  # skipped known_keys before resolve()
    # "Shared Fresh" resolved once per seed (actually once total across seeds + providers!)
    assert resolved_titles.count("Shared Fresh") == 1
    # Overlapped: 3 radios (0.18s) overlapped with 3 outside (0.06s parallel) -> well under 0.36s serial sum
    assert elapsed < 0.35

    # Per-resolve outside_deadline enforcement: once deadline passes during resolve(), remaining tracks stop resolving
    deadline_calls = []

    def slow_resolve(t):
        deadline_calls.append(t["title"])
        time.sleep(0.06)
        return {"video_id": f"dl{len(deadline_calls):09d}", "title": t["title"], "artists": t["artists"], "album": "Alb"}

    def many_outside(seed):
        return {"spotify": [{"title": f"Fresh {i}", "artists": [f"Band {i}"]} for i in range(6)]}

    old_budget = genius.OUTSIDE_BUDGET
    genius.OUTSIDE_BUDGET = 0.08
    try:
        genius.build(s, SlowRadioYTM(), set(), random.Random(1), outside=many_outside, resolve=slow_resolve)
    finally:
        genius.OUTSIDE_BUDGET = old_budget
    assert len(deadline_calls) < 6  # deadline checked before each resolve(t)


def test_genius_moment_continues_past_empty_radio_and_empty_string_excluded_from_orbit(tmp_path):
    import random

    from tapedeck import genius
    from tapedeck.models import Track
    from tapedeck.store import Store

    s = Store(tmp_path / "m.db")
    now = time.time()
    # 12 higher-score songs at a different hour fill pick_seeds(pool=12), keeping moment candidates out of seed_ids
    other_ts = now - 8 * 3600
    for i in range(12):
        t = {"video_id": f"topSng{i:05d}", "title": f"Top {i}", "artists": [f"TopArt{i}"], "album": "A"}
        for _ in range(4):
            s.add_event(t, "finish", ts=other_ts)
    # Two current-hour non-seed candidates: momentFail has higher score than momentGood, but its radio fails/empty
    s.add_event({"video_id": "momentFail1", "title": "Fail Moment", "artists": ["FailArt"], "album": "A"}, "finish", ts=now)
    s.add_event({"video_id": "momentFail1", "title": "Fail Moment", "artists": ["FailArt"], "album": "A"}, "play", ts=now)
    s.add_event({"video_id": "momentGood1", "title": "Good Moment", "artists": ["GoodArt"], "album": "A"}, "play", ts=now)
    # Artist-less / punctuation-only song must NOT put "" into orbit (would match unrelated playlists!)
    s.add_event({"video_id": "punctOnly01", "title": "Punct", "artists": ["!!!"], "album": "A"}, "finish", ts=other_ts)

    class MomentYTM:
        def radio(self, vid, limit=25):
            if vid == "momentFail1":
                return []
            if vid == "momentGood1":
                return [
                    Track(f"Moment Pick {k}", [f"MomentArt{k}"], video_id=f"momPick{k:04d}", album="AlbM")
                    for k in range(8)
                ]
            tag = vid[-2:]
            return [
                Track(f"TopR {tag} {k}", [f"TopArt{(int(tag) + k) % 12}"], video_id=f"r{tag}k{k:07d}", album="A")
                for k in range(5)
            ] + [
                Track(f"Exp {tag} {k}", [f"Explore{tag}{k}"], video_id=f"e{tag}k{k:07d}", album="E")
                for k in range(2)
            ]

        def artist(self, cid):
            return {"name": cid}

        def home(self, limit=6):
            return [
                {"title": "Unrelated Playlists", "items": [
                    Track("Mix 1", ["Stranger A, ..."], kind="playlist", playlist_id="PL1"),
                    Track("Mix 2", ["Stranger B, ..."], kind="playlist", playlist_id="PL2"),
                    Track("Mix 3", ["Stranger C, ..."], kind="playlist", playlist_id="PL3"),
                ]},
            ]

    feed = genius.build(s, MomentYTM(), set(), random.Random(1))
    moment = next((sh for sh in feed["shelves"] if sh["id"] == "moment"), None)
    assert moment is not None and "Good Moment" in moment["subtitle"]
    assert all(sh["title"] != "Unrelated Playlists" for sh in feed["shelves"])


def test_genius_orbit_empty_string_personal_home_used_mark_moment_and_private_banned(tmp_path, monkeypatch):
    import random

    from tapedeck import genius
    from tapedeck.models import Track
    from tapedeck.store import Store

    s = Store(tmp_path / "g.db")
    # Seed with an artist-less / punctuation-only track + a real track
    s.add_event({"video_id": "punctSong01", "title": "Punct", "artists": ["!!!"], "album": "A"}, "finish")
    s.add_event({"video_id": "realSong001", "title": "Real", "artists": ["Known Artist"], "artist_id": "UCknown", "album": "A"}, "finish")
    # A private disliked song that is ALSO in the public catalog
    s.add_event({"video_id": "privDislike", "title": "Private Hit", "artists": ["Secret Star"]}, "dislike")

    class CustomYTM:
        def radio(self, vid, limit=25):
            if vid == "momentFail1":
                return []  # fails/empty: moment loop MUST continue to next candidate
            return [Track(f"R {vid} {k}", ["Known Artist"], video_id=f"{vid[:5]}r{k:05d}", album="Alb") for k in range(3)]

        def artist(self, cid):
            return {"name": None, "related": {"results": [{"browseId": "UCrel", "title": "Rel"}]}}

        def home(self, limit=6):
            return [
                # Anonymous shelf 1: only 2 matching items -> dropped (< 3), MUST NOT mark items in _Used!
                {"title": "Dropped Shelf", "items": [
                    Track("Shared Home 1", ["Known Artist"], video_id="homeKeep001", album="H"),
                    Track("Shared Home 2", ["Known Artist"], video_id="homeKeep002", album="H"),
                    Track("Unrelated", ["Stranger"], video_id="homeDrop001", album="H"),
                ]},
                # Anonymous shelf 2: has 3 matching items including homeKeep001 & homeKeep002
                {"title": "Kept Shelf", "items": [
                    Track("Shared Home 1", ["Known Artist"], video_id="homeKeep001", album="H"),
                    Track("Shared Home 2", ["Known Artist"], video_id="homeKeep002", album="H"),
                    Track("Shared Home 3", ["Known Artist"], video_id="homeKeep003", album="H"),
                ]},
            ]

    # 1) Anonymous home: dropped shelf does NOT consume homeKeep001/002; "Artists like None" never rendered;
    #    exclude active keeps private disliked song out of banned so public catalog doesn't leak presence gap!
    def fake_catalog():
        return [{"id": "catalog-trending", "title": "Trending", "items": [
            Track("Private Hit", ["Secret Star"], video_id="privDislike", album="C"),
            Track("Public Hit", ["Pop Star"], video_id="pubCat00001", album="C"),
        ]}]

    feed_agent = genius.build(
        s, CustomYTM(), set(), random.Random(1),
        exclude=lambda t: t.get("video_id") == "privDislike" or "Secret Star" in (t.get("artists") or []),
        catalog=fake_catalog,
    )
    kept = next((sh for sh in feed_agent["shelves"] if sh["title"] == "Kept Shelf"), None)
    assert kept is not None and [t["video_id"] for t in kept["items"]] == ["homeKeep001", "homeKeep002", "homeKeep003"]
    assert all("None" not in sh["title"] for sh in feed_agent["shelves"])
    cat_shelf = next(sh for sh in feed_agent["shelves"] if sh["id"] == "catalog-trending")
    assert "privDislike" in [t["video_id"] for t in cat_shelf["items"]]  # no presence-gap leak for agent

    # 2) personal_home (personal=True) is NOT filtered by anonymous orbit even when seeds exist!
    def fake_personal_home():
        return [{"title": "Personal Discovery", "items": [
            Track("Brand New Discovery", ["Never Played Artist"], video_id="persDisc001", album="P"),
        ]}]

    feed_personal = genius.build(s, CustomYTM(), set(), random.Random(1), personal_home=fake_personal_home)
    pers = next((sh for sh in feed_personal["shelves"] if sh["title"] == "Personal Discovery"), None)
    assert pers is not None and pers["items"][0]["video_id"] == "persDisc001"


def test_genius_history_uses_store_history_summary_when_available(tmp_path):
    from tapedeck.genius import _history

    called = []

    class StoreWithSummary:
        def history_summary(self, keep=None):
            called.append(keep)
            return {"last": {"v1": 100.0}, "hours": {}, "artists": {}}

    res = _history(StoreWithSummary(), {"v1"})
    assert called == [{"v1"}]
    assert res == {"last": {"v1": 100.0}, "hours": {}, "artists": {}}
