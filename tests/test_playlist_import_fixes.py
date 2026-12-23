"""Review fixes for playlist import (PR #11): restarts, deletes mid-import, limits, bad data and upstream errors."""
import json
import threading

import pytest
import requests
from starlette.testclient import TestClient
from ytmusicapi.exceptions import YTMusicError, YTMusicServerError

from tapedeck import apple, config, importer, service, spotify
from tapedeck.models import Track, Unreachable
from tapedeck.server import create_app
from tapedeck.store import Store
from tapedeck.ytm import YTM

OWNER, AGENT = "owner-token-0123456789", "agent-token-0123456789"
H = {"Authorization": f"Bearer {OWNER}"}
YT_LINK = "https://music.youtube.com/playlist?list=PLgym"


def _app():
    return TestClient(create_app({"owner": OWNER, "agent": AGENT}, prewarm=False))


@pytest.fixture
def client(deck_env):
    deck_env.playlist_tracks = lambda pid, limit=100: ({"title": "  Gym  "}, [
        Track(title="Lift", artists=["X"], video_id="lllllllllll")])
    with _app() as c:
        yield c
    service.wait_imports()


class MatchYTM:
    def match(self, want):
        return Track(title=want.title, artists=want.artists, video_id=(want.title[:1] * 11))


def _songs(*titles):
    return [Track(title=t, artists=["Band"]) for t in titles]


# ---- 2: a restart or a broken database never leaves a playlist "importing" forever ---------------------------------
def test_restart_marks_unfinished_imports_failed(deck_env):
    mine, theirs = Store(), Store(account="sam")
    stuck = mine.create_playlist("Half done", source="spotify", source_url="https://open.spotify.com/playlist/x",
                                 state="importing")
    other = theirs.create_playlist("Also stuck", state="importing")
    done = mine.create_playlist("Finished")
    with _app():
        pass
    assert mine.playlist_meta(stuck)["state"] == "failed"
    assert theirs.playlist_meta(other)["state"] == "failed", "every account's stuck imports"
    assert mine.playlist_meta(done)["state"] == "ready"
    assert mine.playlist_meta(stuck)["source_url"], "Retry needs the link"


def test_retry_fills_the_stopped_playlist_and_keeps_what_was_added_to_it(client, deck_env):
    songs = [Track(title=t, artists=["X"], video_id=t[:1].lower() * 11) for t in ("Lift", "Run", "Lift", "Push")]
    deck_env.playlist_tracks = lambda pid, limit=100: ({"title": "Gym"}, songs)
    mine = Store()
    pid = mine.create_playlist("Gym", source="youtube", source_url=YT_LINK, state="importing")
    mine.add_playlist_items(pid, [songs[0].to_dict()])
    mine.fail_importing_playlists()  # the server restarted after one song
    assert client.put(f"/api/my/playlists/{pid}", json={"name": "Leg day"}, headers=H).status_code == 200
    own = {"video_id": "ooooooooooo", "title": "My own", "artists": ["Me"]}
    assert client.post(f"/api/playlists/{pid}/items", json={"track": own}, headers=H).status_code == 201

    r = client.post("/api/my/playlists/import", json={"link": YT_LINK, "into": pid}, headers=H)
    assert (r.status_code, r.json()["id"], r.json()["name"]) == (201, pid, "Leg day")
    service.wait_imports()
    got = client.get(f"/api/my/playlists/{pid}", headers=H).json()
    assert (got["name"], got["state"]) == ("Leg day", "ready")
    # The song it already had once is not added again; the second "Lift" of the source is.
    assert [i["track"]["title"] for i in got["items"]] == ["Lift", "My own", "Run", "Lift", "Push"]
    assert len(client.get("/api/my/playlists", headers=H).json()) == 1

    # Only a stopped import of one's own: a finished one keeps what was taken out of it.
    again = client.post("/api/my/playlists/import", json={"link": YT_LINK, "into": pid}, headers=H)
    assert again.status_code == 409 and "finished" in again.json()["error"]
    theirs = Store(account="sam").create_playlist("Theirs", source_url=YT_LINK, state="failed")
    assert client.post("/api/my/playlists/import", json={"link": YT_LINK, "into": theirs}, headers=H).status_code == 404


def test_fill_marks_failed_when_the_store_cannot_open(tmp_path):
    s = Store(tmp_path / "t.db")
    pid = s.create_playlist("Locked", state="importing")
    calls = []

    def open_store():
        calls.append(1)
        if len(calls) == 1:
            raise RuntimeError("database is locked")
        return Store(tmp_path / "t.db")

    importer.fill(open_store, MatchYTM(), pid, _songs("Alpha"))  # must not raise on its background thread
    assert s.playlist_meta(pid)["state"] == "failed"


# ---- 3: deleting a playlist while it imports -----------------------------------------------------------------------
def test_deleting_a_playlist_mid_import_stops_the_fill(tmp_path):
    s = Store(tmp_path / "t.db")
    pid = s.create_playlist("Going away", state="importing")
    resolved = []

    def resolve(ytm, store, t):
        resolved.append(t["title"])
        if len(resolved) == 1:
            Store(tmp_path / "t.db").delete_playlist(pid)
        return {**t, "video_id": "v" * 11}

    wanted = _songs(*[f"Song {i}" for i in range(35)])
    importer.fill(lambda: Store(tmp_path / "t.db"), MatchYTM(), pid, wanted, resolve=resolve)
    rows = s.db.execute("SELECT COUNT(*) FROM playlist_items WHERE playlist_id=?", (pid,)).fetchone()[0]
    assert rows == 0, "no orphan songs for a deleted playlist"
    assert len(resolved) <= importer.BATCH, "matching stops after the batch in flight"
    assert s.playlist_meta(pid) is None


def test_bulk_add_refuses_a_playlist_that_does_not_exist(tmp_path):
    s = Store(tmp_path / "t.db")
    pid = s.create_playlist("Mine")
    with pytest.raises(LookupError):
        s.add_playlist_items("td-000000000000", [{"video_id": "aaaaaaaaaaa", "title": "A"}])
    with pytest.raises(LookupError):
        Store(tmp_path / "t.db", account="sam").add_playlist_items(pid, [{"video_id": "aaaaaaaaaaa", "title": "A"}])
    assert s.playlist_items(pid) == []


# ---- 4: the YouTube playlist cache and the 1000-song limit ---------------------------------------------------------
class RecordingApi:
    def __init__(self, n):
        self.n, self.limits = n, []

    def get_playlist(self, playlist_id, limit=100):
        self.limits.append(limit)
        rows = [{"videoId": f"v{i:010d}", "title": f"T{i}", "artists": [{"name": "A", "id": None}]}
                for i in range(min(self.n, limit))]
        return {"title": "Big", "trackCount": self.n, "tracks": rows}


def _real_ytm(api):
    y = YTM.__new__(YTM)
    y.api, y.gap, y._last, y._cache = api, 0.0, 0.0, {}
    y._lock, y._cache_lock = threading.Lock(), threading.Lock()
    return y


def test_a_short_playlist_view_does_not_shorten_a_later_import():
    y = _real_ytm(RecordingApi(1500))
    assert len(y.playlist_tracks("PLbig", limit=100)[1]) == 100
    _, _, tracks, truncated = importer.read_link("https://music.youtube.com/playlist?list=PLbig", y)
    assert len(tracks) == importer.IMPORT_LIMIT
    assert truncated, "1500 songs, 1000 imported: say so"


def test_youtube_import_within_the_limit_is_not_truncated():
    y = _real_ytm(RecordingApi(40))
    _, _, tracks, truncated = importer.read_link("https://music.youtube.com/playlist?list=PLsmall", y)
    assert (len(tracks), truncated) == (40, False)


def test_apple_imports_are_capped_and_say_so(monkeypatch):
    many = [Track(title=f"S{i}", artists=["A"]) for i in range(1200)]
    monkeypatch.setattr(apple, "fetch", lambda link: ("Huge", many))
    _, _, tracks, truncated = importer.read_link("https://music.apple.com/us/playlist/huge/pl.abc", None)
    assert (len(tracks), truncated) == (importer.IMPORT_LIMIT, True)


# ---- 5: one Store per thread, and one bad song never ends the import ------------------------------------------------
def test_one_bad_song_does_not_stop_the_import(tmp_path):
    s = Store(tmp_path / "t.db")
    pid = s.create_playlist("Mixed", state="importing")
    opened = []

    def open_store():
        st = Store(tmp_path / "t.db")
        opened.append(st)
        return st

    def resolve(ytm, store, t):
        if t["title"] == "Beta":
            raise RuntimeError("network blip")
        return {**t, "video_id": t["title"][:1] * 11}

    titles = ["Alpha", "Beta", "Gamma"] + [f"Song {i}" for i in range(30)]
    missed = importer.fill(open_store, MatchYTM(), pid, _songs(*titles), resolve=resolve)
    assert missed == ["Beta — Band"]
    got = [i["track"]["title"] for i in s.playlist_items(pid)]
    assert got == [t for t in titles if t != "Beta"]
    assert s.playlist_meta(pid)["state"] == "ready"
    assert len(opened) <= importer.WORKERS + 1, f"{len(opened)} stores for {len(titles)} songs: one per thread"
    for st in opened:
        with pytest.raises(Exception, match="closed"):
            st.db.execute("SELECT 1")


# ---- an outage is not a miss ----------------------------------------------------------------------------------------
@pytest.fixture
def import_thirty(deck_env, monkeypatch):
    """Paste a Spotify playlist of 30 songs, all of them on YouTube Music. `trouble(title)` raises where it doesn't answer."""
    monkeypatch.setattr(importer, "TRY_AGAIN", (0, 0))
    find = deck_env.match

    def run(trouble, count=30, into=None):
        def match(want):
            trouble(want.title)
            return find(want)

        songs = _songs(*[f"Song {i}" for i in range(count)])
        monkeypatch.setattr(spotify, "fetch", lambda ref: ("Road trip", songs, False))
        monkeypatch.setattr(deck_env, "match", match)
        deck = service.Deck("owner")
        pid = deck.import_playlist("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M", into)["id"]
        service.wait_imports()
        return deck.my_playlist(pid)
    return run


OFFLINE = requests.ConnectionError("no route to host")
UNREADABLE = KeyError("sectionListRenderer")  # ytmusicapi on a page that is laid out in a new way


@pytest.mark.parametrize(("problem", "first", "count"), [
    (OFFLINE, 13, 30), (YTMusicServerError("Server returned HTTP 429: Too Many Requests."), 13, 30),
    (OFFLINE, 9, 30), (OFFLINE, 0, 1), (UNREADABLE, 0, 30), (UNREADABLE, 9, 30), (UNREADABLE, 0, 1)])
def test_an_import_youtube_music_stops_answering_fails_and_blames_no_song(import_thirty, problem, first, count):
    def trouble(title):
        if int(title.split()[1]) >= first:
            raise problem

    got = import_thirty(trouble, count)
    assert [i["track"]["title"] for i in got["items"]] == [f"Song {i}" for i in range(first)], "what was found stays"
    assert (got["state"], got["missed"]) == ("failed", []), "Retry, and no song called missing"


def test_retry_after_an_outage_goes_on_from_the_first_song_without_an_answer(import_thirty):
    """Song 15 was found while it began. Retry adds at the end, so 13 and 14 would stand behind it for good."""
    def trouble(title):
        if int(title.split()[1]) in (13, 14, *range(16, 30)):
            raise OFFLINE

    stopped = import_thirty(trouble)
    Store().add_playlist_items(stopped["id"], [{"video_id": "ooooooooooo", "title": "My own", "artists": ["Me"]}])
    got = import_thirty(lambda title: None, into=stopped["id"])
    assert (got["id"], got["state"], got["missed"]) == (stopped["id"], "ready", [])
    assert [i["track"]["title"] for i in got["items"]] == [
        *[f"Song {i}" for i in range(13)], "My own", *[f"Song {i}" for i in range(13, 30)]]


def test_retry_in_the_0_6_0_apps_keeps_what_was_put_into_the_playlist(client, import_thirty):
    """They import the link as a new playlist and then delete the stopped one."""
    def trouble(title):
        if int(title.split()[1]) >= 10:
            raise OFFLINE

    old = import_thirty(trouble)["id"]
    client.put(f"/api/my/playlists/{old}", json={"name": "Our summer"}, headers=H)
    own = {"video_id": "ooooooooooo", "title": "My own", "artists": ["Me"]}
    client.post(f"/api/playlists/{old}/items", json={"track": own}, headers=H)
    Store().add_account("sara")
    link = client.post(f"/api/social/playlists/{old}/share", json={"role": "viewer"}, headers=H).json()["link"]
    client.put(f"/api/social/playlists/{old}/people/sara", json={"role": "editor"}, headers=H)

    new = import_thirty(lambda title: None)["id"]
    assert client.delete(f"/api/my/playlists/{old}", headers=H).status_code == 404
    [left] = client.get("/api/my/playlists", headers=H).json()
    assert (left["id"], left["name"], left["state"], new != old) == (new, "Our summer", "ready", True)
    assert [i["track"]["title"] for i in client.get(f"/api/my/playlists/{new}", headers=H).json()["items"]] == [
        *[f"Song {i}" for i in range(10)], "My own", *[f"Song {i}" for i in range(10, 30)]]
    sharing = client.get(f"/api/social/playlists/{new}/share", headers=H).json()
    assert (sharing["link"], [(p["id"], p["role"]) for p in sharing["people"]]) == (link, [("sara", "editor")])
    assert client.get(f"/api/social/shared/{link['code']}", headers=H).json()["name"] == "Our summer"


def test_songs_that_got_no_answer_are_asked_for_again_and_keep_their_place(import_thirty):
    asked = set()

    def trouble(title):
        if title not in asked:
            asked.add(title)
            if 5 <= int(title.split()[1]) < 15:
                raise requests.ReadTimeout("YouTube Music took too long")

    got = import_thirty(trouble)
    assert (got["state"], [i["track"]["title"] for i in got["items"]]) == ("ready", [f"Song {i}" for i in range(30)])


def test_one_song_that_never_gets_an_answer_does_not_stop_the_import(import_thirty):
    def trouble(title):
        if title == "Song 7":
            raise requests.ReadTimeout("YouTube Music took too long")

    got = import_thirty(trouble)
    assert (got["state"], len(got["items"]), got["missed"]) == ("ready", 29, ["Song 7 — Band"])


def test_a_last_song_that_cannot_be_read_does_not_stop_the_import(import_thirty):
    """It has its batch to itself; the songs before it show that YouTube Music's answers can be read."""
    def trouble(title):
        if title == "Song 30":
            raise UNREADABLE

    got = import_thirty(trouble, 31)
    assert (got["state"], len(got["items"]), got["missed"]) == ("ready", 30, ["Song 30 — Band"])


# ---- 6: limits on running imports, a thread-safe cache ------------------------------------------------------------
@pytest.fixture
def slow_fill(monkeypatch):
    gate = threading.Event()
    monkeypatch.setattr(importer, "fill", lambda *a, **k: gate.wait(10))
    yield gate
    gate.set()
    service.wait_imports()


def test_a_second_import_while_one_runs_is_refused(client, slow_fill):
    assert client.post("/api/my/playlists/import", json={"link": YT_LINK}, headers=H).status_code == 201
    r = client.post("/api/my/playlists/import", json={"link": YT_LINK}, headers=H)
    assert r.status_code == 409
    assert "still importing" in r.json()["error"]
    assert len(client.get("/api/my/playlists", headers=H).json()) == 1, "no second, empty playlist"
    slow_fill.set()
    service.wait_imports()
    assert client.post("/api/my/playlists/import", json={"link": YT_LINK}, headers=H).status_code == 201


def test_the_server_caps_imports_across_accounts(client, slow_fill, monkeypatch):
    monkeypatch.setattr(service, "IMPORTS_MAX", 1)
    busy = threading.Thread(target=slow_fill.wait)
    busy.start()
    with service._imports_lock:
        service._imports.append(("sam", busy))
    r = client.post("/api/my/playlists/import", json={"link": YT_LINK}, headers=H)
    assert r.status_code == 409 and "other playlists" in r.json()["error"]
    slow_fill.set()
    busy.join()


def test_finished_imports_are_dropped_from_the_list(client):
    for _ in range(3):
        assert client.post("/api/my/playlists/import", json={"link": YT_LINK}, headers=H).status_code == 201
        with service._imports_lock:
            running = list(service._imports)
        for entry in running:  # wait for it to finish without wait_imports, which also tidies the list
            (entry[1] if isinstance(entry, tuple) else entry).join(10)
    with service._imports_lock:
        assert len(service._imports) == 1, "only the latest import; finished ones are dropped when a new one starts"


def test_ytm_cache_takes_its_lock_for_reads_and_writes():
    y = _real_ytm(RecordingApi(1))
    entered = []

    class Spy:
        def __enter__(self):
            entered.append(1)

        def __exit__(self, *a):
            return False

    y._cache_lock = Spy()
    y._cached(("k",), 60, lambda: 1)
    y._cached(("k",), 60, lambda: 2)
    assert len(entered) >= 3, "the read and the write of a miss, and the read of a hit"


def test_ytm_cache_survives_many_threads_and_stays_bounded():
    y = _real_ytm(RecordingApi(1))
    errors = []

    def work(n):
        try:
            for i in range(400):
                y._cached(("k", n, i), 60, lambda i=i: i)
        except (RuntimeError, KeyError) as e:  # a dict changed or lost a key under another thread
            errors.append(e)

    threads = [threading.Thread(target=work, args=(n,)) for n in range(8)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    assert errors == []
    assert len(y._cache) <= 501


# ---- 7: Apple goes through the configured proxy ------------------------------------------------------------------
def test_apple_fetch_uses_the_configured_proxy(monkeypatch):
    seen = {}
    monkeypatch.setattr(config, "proxies", lambda: {"https": "socks5h://proxy:1080"})

    class Resp:
        status_code = 200
        content = b"<html></html>"

        def raise_for_status(self):
            pass

    def get(url, **kw):
        seen.update(kw)
        return Resp()

    monkeypatch.setattr(apple.requests, "get", get)
    with pytest.raises(ValueError):
        apple.fetch("https://music.apple.com/us/playlist/x/pl.abc")
    assert seen.get("proxies") == {"https": "socks5h://proxy:1080"}


# ---- 8: errors a person can act on -------------------------------------------------------------------------------
@pytest.mark.parametrize("exc", [YTMusicError("nope"), YTMusicServerError("Server returned HTTP 404: Not Found")])
def test_ytmusicapi_errors_say_how_to_share_the_playlist(exc):
    class Raising:
        def playlist_tracks(self, playlist_id, limit=100):
            raise exc

    with pytest.raises(ValueError) as e:
        importer.read_link("https://music.youtube.com/playlist?list=PLgone", Raising())
    assert str(e.value) == importer.YT_NOT_SHARED


def _apple_page(items, ld_name="Mix"):
    data = [{"data": {"sections": [{"id": "track-list", "items": items}]}}]
    ld = {"@type": "MusicPlaylist", "name": ld_name}
    return (f'<script type="application/ld+json">{json.dumps(ld)}</script>'
            f'<script type="application/json" id="serialized-server-data">{json.dumps(data)}</script>')


def test_apple_rows_with_missing_artists_do_not_crash():
    html = _apple_page([
        {"title": "No artist", "artistName": None, "subtitleLinks": None, "duration": 1000},
        {"title": "Odd links", "artistName": "Real", "subtitleLinks": "Real", "duration": 2000},
        {"title": "Number links", "artistName": None, "subtitleLinks": 7, "duration": 3000},
        {"title": "Fine", "artistName": "A & B", "subtitleLinks": [{"title": "A"}, {"title": None}, "B"],
         "duration": 4000},
    ])
    _, tracks = apple.parse_page(html)
    assert [(t.title, t.artists) for t in tracks] == [
        ("No artist", []), ("Odd links", ["Real"]), ("Number links", []), ("Fine", ["A"])]


@pytest.mark.parametrize("raw", ["   ", 42, None, ""])
def test_a_blank_or_odd_name_gets_the_service_default(raw, monkeypatch):
    monkeypatch.setattr(spotify, "fetch", lambda link: (raw, [Track(title="x")], False))
    monkeypatch.setattr(apple, "fetch", lambda link: (raw, [Track(title="x")]))

    class Y:
        def playlist_tracks(self, playlist_id, limit=100):
            return {"title": raw}, [Track(title="x", video_id="xxxxxxxxxxx")]

    assert importer.read_link("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M", Y())[1] == "Spotify playlist"
    assert importer.read_link("https://music.apple.com/us/playlist/x/pl.abc", Y())[1] == "Apple Music playlist"
    assert importer.read_link(YT_LINK, Y())[1] == "YouTube Music playlist"


def test_apple_page_name_that_is_not_text_gets_the_default():
    name, _ = apple.parse_page(_apple_page([{"title": "S", "artistName": "A", "duration": 1000}], ld_name=5))
    assert name == "Apple Music playlist"


@pytest.mark.parametrize(("link", "module", "who"), [
    ("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M", spotify, "Spotify"),
    ("https://music.apple.com/us/playlist/x/pl.abc", apple, "Apple Music"),
])
def test_a_service_that_does_not_answer_is_a_502_naming_it(client, monkeypatch, link, module, who):
    def down(*a, **k):
        raise requests.ConnectionError("connection reset")

    monkeypatch.setattr(module.requests, "get", down)
    r = client.post("/api/my/playlists/import", json={"link": link}, headers=H)
    assert r.status_code == 502
    assert r.json()["error"] == f"{who} didn't answer. Try again in a moment."
    assert client.get("/api/my/playlists", headers=H).json() == []


def test_an_http_error_from_spotify_is_a_502_too(client, monkeypatch):
    class R:
        status_code = 503
        text = ""

        def raise_for_status(self):
            raise requests.HTTPError("503 Server Error")

    monkeypatch.setattr(spotify.requests, "get", lambda *a, **k: R())
    r = client.post("/api/my/playlists/import", json={"link": "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M"},
                    headers=H)
    assert (r.status_code, r.json()["error"]) == (502, spotify.DOWN)


# ---- 10: Spotify status codes, Apple link shapes, the name in the 201 ------------------------------------------------
def _spotify_error_page(**props):
    data = {"props": {"pageProps": {"title": "x", **props}}}
    return f'<script id="__NEXT_DATA__" type="application/json">{json.dumps(data)}</script>'


@pytest.mark.parametrize("props", [{"status": 404}, {"status": 403}, {}])
def test_spotify_error_page_for_private_or_deleted(props):
    with pytest.raises(ValueError, match="private"):
        spotify.parse_embed(_spotify_error_page(**props))


@pytest.mark.parametrize("status", [500, 429, 502])
def test_spotify_error_page_with_another_status_is_spotify_trouble(status):
    with pytest.raises(Unreachable) as e:
        spotify.parse_embed(_spotify_error_page(status=status))
    assert str(e.value) == spotify.DOWN


@pytest.mark.parametrize(("link", "want"), [
    ("https://music.apple.com/us/playlist/pl.u-AbCdEf123", "https://music.apple.com/us/playlist/pl.u-AbCdEf123"),
    ("https://music.apple.com/US/playlist/my-mix/pl.u-AbCdEf123?l=en",
     "https://music.apple.com/us/playlist/my-mix/pl.u-AbCdEf123"),
    ("https://music.apple.com/GB/album/1440857781", "https://music.apple.com/gb/album/1440857781"),
])
def test_apple_links_without_a_name_or_with_an_upper_case_country(link, want):
    assert apple.parse_link(link) == want
    assert importer.classify(link) == ("apple", link)


def test_import_answers_with_the_name_it_stored(client):
    body = client.post("/api/my/playlists/import", json={"link": YT_LINK}, headers=H).json()
    assert body["name"] == "Gym"
    service.wait_imports()
    assert client.get(f"/api/my/playlists/{body['id']}", headers=H).json()["name"] == "Gym"
