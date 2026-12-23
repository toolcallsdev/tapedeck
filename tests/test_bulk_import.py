"""Bringing a whole library over: Spotify, Apple Music and Google Takeout account exports."""
import random
import threading
import time

import pytest
import requests
from export_fixtures import (
    apple_zip,
    library_xml,
    spotify_files,
    spotify_zip,
    takeout_files,
    takeout_zip,
)
from starlette.testclient import TestClient

from tapedeck import bulk, exports, genius, service
from tapedeck.models import Track
from tapedeck.server import create_app
from tapedeck.store import Store

OWNER, AGENT = "owner-token-0123456789", "agent-token-0123456789"
H = {"Authorization": f"Bearer {OWNER}"}
ZIP = {**H, "Content-Type": "application/zip"}


def _vid(title: str) -> str:
    return (title.replace(" ", "").lower() + "xxxxxxxxxxx")[:11]


class CatalogYTM:
    """YouTube Music for these tests: every song matches except "Nowhere Song"; one channel is an artist."""

    def __init__(self):
        self.fail = 0  # this many lookups raise a network error first

    def _maybe_fail(self):
        if self.fail:
            self.fail -= 1
            raise requests.ConnectionError("offline")

    def match(self, want: Track):
        self._maybe_fail()
        if want.title == "Nowhere Song":
            return None
        return Track(title=want.title, artists=want.artists, album=want.album, video_id=_vid(want.title),
                     artist_id="UC" + _vid(want.artist))

    def song(self, video_id):
        self._maybe_fail()
        if video_id == "ccccccccccc":
            raise LookupError("YouTube Music has no track with id ccccccccccc (KeyError)")
        return Track(title=f"Song {video_id[:3]}", artists=["Someone"], video_id=video_id)

    def artist(self, channel_id):
        self._maybe_fail()
        if channel_id == "UCartist0000000000000001":
            return {"name": "The Artist", "radioId": "RDEMx", "songs": {"results": []}}
        raise KeyError("header")  # what ytmusicapi does on a channel that isn't an artist

    def search_artists(self, name, limit=10):
        self._maybe_fail()
        return [Track(title=name, kind="artist", artist_id="UCsearch" + _vid(name))]


# ---- reading the files -----------------------------------------------------------------------------------------------
def test_spotify_zip_gives_playlists_likes_and_artists(tmp_path):
    (tmp_path / "my_spotify_data.zip").write_bytes(spotify_zip())
    lib = exports.read(exports.Export.from_path(tmp_path / "my_spotify_data.zip"))
    assert lib.service == "spotify"
    assert [(p.name, [t.title for t in p.songs]) for p in lib.playlists] == [
        ("Road Trip", ["Panama", "Nowhere Song"]), ("Focus", ["Get Lucky"])], "episodes and local files are skipped"
    assert lib.playlists[0].songs[0].spotify_id == "0abcdefghijklmnopqrstu"
    assert [(t.title, t.artists) for t in lib.likes] == [("Get Lucky", ["Daft Punk"]), ("Jump", ["Van Halen"])]
    assert lib.artists == [{"name": "Fleetwood Mac"}]


def test_spotify_folder_and_browser_files_read_the_same(tmp_path):
    for name, data in spotify_files().items():
        (tmp_path / name).parent.mkdir(parents=True, exist_ok=True)
        (tmp_path / name).write_bytes(data)
    from_dir = exports.read(exports.Export.from_path(tmp_path))
    from_files = exports.read(exports.Export.from_files(spotify_files()))
    assert [p.name for p in from_dir.playlists] == [p.name for p in from_files.playlists] == ["Road Trip", "Focus"]


def test_apple_privacy_export_zip_of_zips(tmp_path):
    (tmp_path / "apple.zip").write_bytes(apple_zip())
    lib = exports.read(exports.Export.from_path(tmp_path / "apple.zip"))
    assert lib.service == "apple"
    assert [(p.name, [t.title for t in p.songs]) for p in lib.playlists] == [("Gym", ["Panama", "Dreams"])], \
        "folders are skipped, and a song outside the library has no name to match"
    assert [t.title for t in lib.likes] == ["Panama", "Dreams"], "Favorite Status, then Favorites.csv; dislikes skipped"
    assert lib.artists == [{"name": "Daft Punk"}]


def test_music_app_library_xml(tmp_path):
    (tmp_path / "Library.xml").write_bytes(library_xml())
    lib = exports.read(exports.Export.from_path(tmp_path / "Library.xml"))
    assert lib.service == "apple"
    assert [(p.key, p.name, [t.title for t in p.songs]) for p in lib.playlists] == [
        ("ABC123", "Evening", ["Dreams", "Panama"])], "Library, Music and smart playlists are the app's own"
    assert [t.title for t in lib.likes] == ["Panama"]


def test_music_app_text_playlist_in_utf16():
    text = "Name\tArtist\tComposer\tAlbum\nPanama\tVan Halen\t\t1984\nROSÉ Song\tROSÉ\t\tR\n"
    lib = exports.read(exports.Export.from_files({"Road trip.txt": b"\xff\xfe" + text.encode("utf-16-le")}))
    assert [(p.name, [(t.title, t.artists, t.album) for t in p.songs]) for p in lib.playlists] == [
        ("Road trip", [("Panama", ["Van Halen"], "1984"), ("ROSÉ Song", ["ROSÉ"], "R")])]


def test_takeout_new_and_old_playlists_library_and_subscriptions(tmp_path):
    (tmp_path / "takeout.zip").write_bytes(takeout_zip())
    lib = exports.read(exports.Export.from_path(tmp_path / "takeout.zip"))
    assert lib.service == "youtube"
    got = {p.name: [(t.video_id, t.title) for t in p.songs] for p in lib.playlists}
    assert got == {"Gym": [("aaaaaaaaaaa", "Takeout Song"), ("-bbbbbbbbbb", "")], "Old mix": [("ccccccccccc", "")]}, \
        "titles come from the library file where it has them; Watch later is skipped; ids are trimmed"
    assert [(t.title, t.artists) for t in lib.likes] == [("Takeout Song", ["Singer", "Guest"])]
    assert lib.artists == [{"name": "The Artist", "artist_id": "UCartist0000000000000001"},
                           {"name": "A Vlogger", "artist_id": "UCvlogger000000000000001"}]


def test_anything_else_says_what_to_choose(tmp_path):
    with pytest.raises(ValueError, match="Spotify, Apple Music or YouTube Music"):
        exports.read(exports.Export.from_files({"notes.txt": b"hello"}))
    (tmp_path / "cat.jpg").write_bytes(b"x")
    with pytest.raises(ValueError, match="zip file or folder"):
        exports.Export.from_path(tmp_path / "cat.jpg")


# ---- importing over HTTP -----------------------------------------------------------------------------------------
@pytest.fixture
def ytm(deck_env, monkeypatch):
    fake = CatalogYTM()
    monkeypatch.setattr(service, "_ytm", fake)
    return fake


@pytest.fixture
def client(ytm):
    with TestClient(create_app({"owner": OWNER, "agent": AGENT}, prewarm=False)) as c:
        yield c


def _import(client, data: bytes):
    r = client.post("/api/my/import", content=data, headers=ZIP)
    assert r.status_code == 201, r.text
    service.wait_imports()
    return client.get("/api/my/import", headers=H).json()


def test_spotify_export_end_to_end(client):
    job = _import(client, spotify_zip())
    assert job["state"] == "done"
    assert (job["playlists"], job["songs"]["matched"], job["songs"]["total"]) == (2, 2, 3)
    assert (job["likes"]["added"], job["artists"]["added"]) == (2, 1)
    assert job["missed"] == ["Nowhere Song — Nobody Band"]
    lists = {p["name"]: p for p in client.get("/api/my/playlists", headers=H).json()}
    assert (lists["Road Trip"]["count"], lists["Focus"]["count"], lists["Road Trip"]["state"]) == (1, 1, "ready")
    road = client.get(f"/api/my/playlists/{lists['Road Trip']['id']}", headers=H).json()
    assert road["missed"] == ["Nowhere Song — Nobody Band"]
    assert {t["title"] for t in client.get("/api/likes", headers=H).json()} == {"Get Lucky", "Jump"}
    assert "Fleetwood Mac" in [a["name"] for a in client.get("/api/taste", headers=H).json()]


def test_importing_the_same_export_again_adds_nothing(client):
    _import(client, spotify_zip())
    before = client.get("/api/my/playlists", headers=H).json()
    again = _import(client, spotify_zip())
    assert again["state"] == "done"
    assert (again["songs"]["added"], again["likes"]["added"], again["artists"]["added"]) == (0, 0, 0)
    after = client.get("/api/my/playlists", headers=H).json()
    assert sorted((p["id"], p["count"]) for p in after) == sorted((p["id"], p["count"]) for p in before)
    assert len(client.get("/api/likes", headers=H).json()) == 2


def test_folder_files_as_json_and_takeout_lookups(client):
    files = {k: v.decode() for k, v in takeout_files().items()}
    r = client.post("/api/my/import", json={"files": files}, headers=H)
    assert r.status_code == 201, r.text
    service.wait_imports()
    job = client.get("/api/my/import", headers=H).json()
    assert job["service"] == "youtube" and job["state"] == "done"
    assert job["songs"] == {"total": 3, "done": 3, "matched": 2, "added": 2}, "a deleted video is a miss"
    assert job["artists"]["matched"] == 1, "a channel that isn't an artist is a miss, not an artist"
    assert sorted(job["missed"]) == ["A Vlogger", "ccccccccccc"]
    gym = next(p for p in client.get("/api/my/playlists", headers=H).json() if p["name"] == "Gym")
    items = client.get(f"/api/my/playlists/{gym['id']}", headers=H).json()["items"]
    assert [i["track"]["video_id"] for i in items] == ["aaaaaaaaaaa", "-bbbbbbbbbb"]
    assert items[1]["track"]["title"] == "Song -bb", "a bare video id gets its title from YouTube Music"


def test_songs_from_a_takeout_library_file_get_their_cover_and_length(client, ytm, monkeypatch):
    asked = []

    def song(video_id):
        asked.append(video_id)
        if video_id != "aaaaaaaaaaa":
            raise LookupError(f"YouTube Music has no track with id {video_id} (KeyError)")
        return Track(title="Takeout Song", artists=["Singer", "Guest"], video_id=video_id, duration=200, cover="https://lh3/a")
    monkeypatch.setattr(ytm, "song", song)
    assert _import(client, takeout_zip())["state"] == "done"
    gym = next(p for p in client.get("/api/my/playlists", headers=H).json() if p["name"] == "Gym")
    songs = [i["track"] for i in client.get(f"/api/my/playlists/{gym['id']}", headers=H).json()["items"]]
    for t in (*songs, *client.get("/api/likes", headers=H).json()):
        assert (t["title"], t["album"], t["cover"], t["duration"]) == ("Takeout Song", "Some Album", "https://lh3/a", 200)
    assert len(songs) == 1 and asked.count("aaaaaaaaaaa") == 1, "in a playlist and liked: asked for once"


@pytest.mark.parametrize("problem", [LookupError("YouTube Music has no track with id readyready1 (KeyError)"),
                                     requests.ReadTimeout("too long"), TypeError("odd row")])
def test_a_library_song_comes_over_also_when_youtube_music_never_shows_it(ytm, monkeypatch, problem):
    real = ytm.song

    def song(video_id):
        if video_id == "readyready1":
            raise problem
        return real(video_id)
    monkeypatch.setattr(ytm, "song", song)
    store = Store(account="owner")
    songs = [{"title": "Ready", "artists": ["X"], "video_id": "readyready1"}, {"title": "", "video_id": "aaaaaaaaaaa"}]
    iid = store.start_import("youtube", [("k", "Mix", songs)], [], [])
    assert bulk.run(iid, "owner", ytm, lambda a: Store(account=a), service.match_cached, sleep=lambda s: None) == "done"
    assert [i["track"]["title"] for i in store.playlist_items(store.playlists()[0]["id"])] == ["Ready", "Song aaa"]
    assert store.import_summary(iid)["missed"] == []


def test_one_import_at_a_time_and_agents_cannot_import(client):
    Store(account="owner").start_import("spotify", [], [{"title": "x", "artists": ["y"]}], [])
    assert client.post("/api/my/import", content=spotify_zip(), headers=ZIP).status_code == 409
    ha = {"Authorization": f"Bearer {AGENT}"}
    assert client.get("/api/my/import", headers=ha).status_code == 403
    assert client.post("/api/my/import", content=spotify_zip(),
                       headers={**ha, "Content-Type": "application/zip"}).status_code == 403


def test_a_file_that_is_not_an_export_fails_with_nothing_saved(client):
    assert client.post("/api/my/import", content=b"not a zip", headers=ZIP).status_code == 400
    assert client.get("/api/my/import", headers=H).json() is None
    assert not list((service.config.data_dir() / "import-upload").glob("*")), "the upload is removed"


# ---- surviving a restart and a network outage --------------------------------------------------------------------
def _start(store: Store, files: dict[str, bytes]) -> int:
    lib = exports.read(exports.Export.from_files(files))
    return store.start_import(lib.service, [(p.key, p.name, [t.to_dict() for t in p.songs]) for p in lib.playlists],
                              [t.to_dict() for t in lib.likes], lib.artists)


def test_a_stopped_import_resumes_where_it_stopped(ytm):
    store = Store(account="owner")
    iid = _start(store, spotify_files())
    stop = threading.Event()

    def match_then_stop(y, s, t):
        stop.set()  # the server goes down during the first batch
        return service.match_cached(y, s, t)

    bulk.BATCH, batch = 2, bulk.BATCH
    try:
        assert bulk.run(iid, "owner", ytm, lambda a: Store(account=a), match_then_stop, stop=stop) == "matching"
    finally:
        bulk.BATCH = batch
    half = store.import_summary(iid)
    assert half["state"] == "matching" and 0 < half["done"] < half["total"]
    assert service.resume_imports() == 1, "the next start finds the half-done import"
    service.wait_imports()
    job = store.import_summary(iid)
    assert job["state"] == "done" and job["done"] == job["total"]
    road = next(p for p in store.playlists() if p["name"] == "Road Trip")
    assert road["count"] == 1, "nothing written twice"


def test_stopping_the_server_leaves_an_import_for_the_next_start(ytm, monkeypatch):
    """The import's thread can outlive the server: Python waits at exit for lookups under way, such as a feed's."""
    real, asked, stopped = ytm.match, threading.Event(), threading.Event()

    def match(want):
        asked.set()
        stopped.wait(20)
        return real(want)
    monkeypatch.setattr(ytm, "match", match)
    store = Store(account="owner")
    songs = [{"title": f"Song {i}", "artists": ["X"]} for i in range(3 * bulk.BATCH)]
    iid = store.start_import("spotify", [("k", "Mix", songs)], [], [])
    with TestClient(create_app({"owner": OWNER, "agent": AGENT}, prewarm=False)):
        assert asked.wait(20)
    stopped.set()
    service.wait_imports()
    job = store.import_summary(iid)
    assert (job["state"], job["error"], job["done"]) == ("matching", None, bulk.BATCH), "it ends after the batch under way"
    assert service.resume_imports() == 1
    service.wait_imports()
    assert store.import_summary(iid)["songs"]["matched"] == len(songs)


def test_a_batch_python_refuses_while_the_server_stops_is_not_a_failed_import(ytm, monkeypatch):
    store, stop = Store(account="owner"), threading.Event()
    iid = store.start_import("spotify", [("k", "Mix", [{"title": "Song", "artists": ["X"]}])], [], [])

    class Exiting(Store):
        def pending_items(self, *a):
            stop.set()
            monkeypatch.setattr("concurrent.futures.thread._shutdown", True)  # Python is exiting: no pool takes new work
            return super().pending_items(*a)
    assert bulk.run(iid, "owner", ytm, lambda a: Exiting(account=a), service.match_cached, stop=stop) == "matching"
    job = store.import_summary(iid)
    assert (job["state"], job["error"]) == ("matching", None)


def test_a_network_error_retries_instead_of_counting_a_miss(ytm):
    ytm.fail = 3
    store = Store(account="owner")
    iid = store.start_import("spotify", [("k", "Mix", [{"title": "Panama", "artists": ["Van Halen"]}])], [], [])
    waits = []
    assert bulk.run(iid, "owner", ytm, lambda a: Store(account=a), service.match_cached, sleep=waits.append) == "done"
    job = store.import_summary(iid)
    assert (job["songs"]["matched"], job["missed"], len(waits)) == (1, [], 3)


def test_a_song_that_needed_a_second_try_keeps_its_place_in_the_playlist(ytm, monkeypatch):
    real, slow = ytm.match, {"Song 2", "Song 5", "Song 33"}

    def match(want):
        if want.title in slow:
            slow.discard(want.title)
            raise requests.ReadTimeout("YouTube Music took too long")
        return real(want)
    monkeypatch.setattr(ytm, "match", match)
    store, titles = Store(account="owner"), [f"Song {i}" for i in range(1, 41)]
    other = ("o", "Other", [{"title": f"Other {i}", "artists": ["Band"]} for i in range(20)])
    for count, before in ((30, [other]), (40, [])):  # the second time the playlist has 10 new songs
        songs = [{"title": t, "artists": ["Band"]} for t in titles[:count]]
        iid = store.start_import("spotify", [*before, ("k", "Mix", songs)], [], [])
        assert bulk.run(iid, "owner", ytm, lambda a: Store(account=a), service.match_cached, sleep=lambda s: None) == "done"
        mix = next(p["id"] for p in store.playlists() if p["name"] == "Mix")
        assert [i["track"]["title"] for i in store.playlist_items(mix)] == titles[:count]
    assert not slow


def test_an_import_an_older_tapedeck_started_goes_on_after_the_update(ytm):
    store = Store(account="owner")
    iid = store.start_import("spotify", [("k", "Mix", [{"title": t, "artists": ["Band"]} for t in ("One", "Two", "Three")])], [], [])
    store.db.execute("UPDATE import_items SET want=json_remove(want, '$.slot')")  # 0.6.0 stored no places
    store.db.commit()
    assert bulk.run(iid, "owner", ytm, lambda a: Store(account=a), service.match_cached, sleep=lambda s: None) == "done"
    assert [i["track"]["title"] for i in store.playlist_items(store.playlists()[0]["id"])] == ["One", "Two", "Three"]


def test_an_outage_that_never_ends_fails_the_import_with_a_way_out(ytm, monkeypatch):
    ytm.fail = 10 ** 6
    monkeypatch.setattr(bulk, "GIVE_UP_AFTER", 3)
    store = Store(account="owner")
    iid = store.start_import("spotify", [("k", "Mix", [{"title": "Panama", "artists": ["Van Halen"]}])], [], [])
    assert bulk.run(iid, "owner", ytm, lambda a: Store(account=a), service.match_cached,
                    sleep=lambda s: None) == "failed"
    job = store.import_summary(iid)
    assert job["state"] == "failed" and "Import again" in job["error"]
    assert store.playlists()[0]["state"] == "failed"


def test_a_stopped_import_marks_only_unfinished_playlists_and_their_retry_says_what_to_do(client):
    store = Store(account="owner")
    song = {"title": "Panama", "artists": ["Van Halen"]}
    iid = store.start_import("spotify", [("Road trip", "Road trip", [song]), ("Gym", "Gym", [song])], [], [])
    store.settle_items(iid, [(store.pending_items(iid, 1)[0], {**song, "video_id": "panamaxxxxx"})])
    store.finish_import(iid, "failed", "YouTube Music stopped answering. Import again to finish.")
    lists = {p["name"]: p for p in client.get("/api/my/playlists", headers=H).json()}
    assert {name: p["state"] for name, p in lists.items()} == {"Road trip": "ready", "Gym": "failed"}
    page = client.get(f"/api/my/playlists/{lists['Gym']['id']}", headers=H).json()
    # The apps' Retry sends whatever source_url the page has as a link.
    r = client.post("/api/my/playlists/import", json={"link": page["source_url"]}, headers=H)
    assert (r.status_code, r.json()["error"]) == (
        400, "This playlist came from a library export. Import the export again to finish it.")


# ---- followed artists shape the feed -----------------------------------------------------------------------------
def test_followed_artists_give_mixes_with_no_listening(deck_env, tmp_path):
    s = Store(tmp_path / "t.db")
    iid = s.start_import("spotify", [], [], [{"name": "Fleetwood Mac"}])
    s.settle_items(iid, [(s.pending_items(iid, 1)[0], {"name": "Fleetwood Mac", "artist_id": "UCfleetwood00000000000001"})])
    feed = genius.build(s, deck_env, set(), rng=random.Random(1))
    assert not feed["cold_start"]
    assert [sh["title"] for sh in feed["shelves"] if sh["id"].startswith("mix-")] == ["Fleetwood Mac Mix"]
    assert s.top_artists()[0]["name"] == "Fleetwood Mac"


# ---- limits: a hostile or broken upload can't fill memory ---------------------------------------------------------
def test_one_file_over_the_cap_is_refused(tmp_path, monkeypatch):
    import zipfile
    monkeypatch.setattr(exports, "MAX_FILE", 1000)
    with zipfile.ZipFile(tmp_path / "big.zip", "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("Spotify Account Data/YourLibrary.json", b"{" + b" " * 50_000 + b"}")
    with pytest.raises(ValueError, match="too large"):
        exports.read(exports.Export.from_path(tmp_path / "big.zip"))


def test_many_files_under_the_cap_still_stop_at_the_total_budget(monkeypatch):
    monkeypatch.setattr(exports, "MAX_TOTAL", 10_000)
    files = {f"Spotify Account Data/Playlist{i}.json": b'{"playlists": []}' + b" " * 4000 for i in range(1, 6)}
    with pytest.raises(ValueError, match="too large"):
        exports.read(exports.Export.from_files(files))


def test_zips_nested_deeper_than_apple_uses_are_not_opened(tmp_path):
    import io
    import zipfile

    def wrap(name, data):
        buf = io.BytesIO()
        with zipfile.ZipFile(buf, "w") as z:
            z.writestr(name, data)
        return buf.getvalue()
    inner = wrap("Spotify Account Data/YourLibrary.json", b'{"artists": [{"name": "Deep"}]}')
    (tmp_path / "deep.zip").write_bytes(wrap("a.zip", wrap("b.zip", wrap("c.zip", inner))))
    assert exports.Export.from_path(tmp_path / "deep.zip").names() == []
    (tmp_path / "ok.zip").write_bytes(wrap("a.zip", wrap("b.zip", inner)))
    assert exports.Export.from_path(tmp_path / "ok.zip").names() == ["a.zip/b.zip/Spotify Account Data/YourLibrary.json"]


def test_a_json_upload_is_capped_by_what_arrives_not_by_content_length(client, monkeypatch):
    from tapedeck import server
    monkeypatch.setattr(server, "IMPORT_FILES_MAX", 100)

    def chunks():  # no Content-Length header: sent chunked
        yield b'{"files": {"a.json": "'
        yield b"x" * 500
        yield b'"}}'
    r = client.post("/api/my/import", content=chunks(), headers={**H, "Content-Type": "application/json"})
    assert r.status_code == 400 and "too large" in r.json()["error"]


def test_only_a_few_zips_inside_a_zip_are_opened(tmp_path, monkeypatch):
    import io
    import zipfile
    monkeypatch.setattr(exports, "MAX_NESTED", 3)
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w") as z:
        for i in range(5):
            inner = io.BytesIO()
            with zipfile.ZipFile(inner, "w") as zi:
                zi.writestr("x.json", b"{}")
            z.writestr(f"part{i}.zip", inner.getvalue())
    (tmp_path / "many.zip").write_bytes(buf.getvalue())
    with pytest.raises(ValueError, match="too many zips"):
        exports.Export.from_path(tmp_path / "many.zip")


def test_all_zips_inside_one_export_share_one_copy_budget(tmp_path, monkeypatch):
    import io
    import zipfile
    inner = io.BytesIO()
    with zipfile.ZipFile(inner, "w") as zi:
        zi.writestr("x.json", b"{}" + b" " * 3000)
    monkeypatch.setattr(exports, "NESTED_MAX", len(inner.getvalue()) * 2 + 10)
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w") as z:
        for i in range(4):
            z.writestr(f"part{i}.zip", inner.getvalue())
    (tmp_path / "parts.zip").write_bytes(buf.getvalue())
    names = exports.Export.from_path(tmp_path / "parts.zip").names()
    assert names == ["part0.zip/x.json", "part1.zip/x.json"], "the third copy would pass the budget, so it is skipped"


# ---- review findings: rate limits, one stubborn song, two uploads at once, odd files -------------------------------
def test_a_rate_limit_retries_and_is_not_cached_but_a_404_is_a_miss(ytm, monkeypatch):
    from ytmusicapi.exceptions import YTMusicServerError
    answers = [YTMusicServerError("Server returned HTTP 429: Too Many Requests.\n"),
               YTMusicServerError("Server returned HTTP 404: Not Found.\n")]

    def song(video_id):
        raise LookupError(f"YouTube Music has no track with id {video_id}") from answers.pop(0)
    monkeypatch.setattr(ytm, "song", song)
    store = Store(account="owner")
    iid = store.start_import("youtube", [("k", "Mix", [{"title": "", "video_id": "zzzzzzzzzzz"}])], [], [])
    waits = []
    assert bulk.run(iid, "owner", ytm, lambda a: Store(account=a), service.match_cached, sleep=waits.append) == "done"
    assert (store.import_summary(iid)["missed"], len(waits)) == (["zzzzzzzzzzz"], 1), "429 waited, 404 missed"


def test_one_song_that_always_errors_becomes_a_miss_without_stalling(ytm, monkeypatch):
    real = ytm.match

    def match(want):
        if want.title == "Cursed":
            raise KeyError("contents")  # an answer ytmusicapi can't parse, every time
        return real(want)
    monkeypatch.setattr(ytm, "match", match)
    store = Store(account="owner")
    songs = [{"title": t, "artists": ["X"]} for t in ("Cursed", "Panama", "Jump")]
    iid = store.start_import("spotify", [("k", "Mix", songs)], [], [])
    waits = []
    assert bulk.run(iid, "owner", ytm, lambda a: Store(account=a), service.match_cached, sleep=waits.append) == "done"
    job = store.import_summary(iid)
    assert (job["songs"]["matched"], job["missed"], waits) == (2, ["Cursed — X"], [])


def test_two_imports_can_not_start_at_once(deck_env):
    from tapedeck.store import ImportRunning
    a, b = Store(account="owner"), Store(account="owner")
    a.start_import("spotify", [("k", "Mix", [{"title": "x", "artists": ["y"]}])], [], [])
    with pytest.raises(ImportRunning):
        b.start_import("spotify", [("k", "Mix", [{"title": "x", "artists": ["y"]}])], [], [])
    assert len(a.playlists()) == 1
    assert Store(account="sam").start_import("spotify", [], [{"title": "x", "artists": ["y"]}], []), \
        "another person can import at the same time"


@pytest.mark.parametrize("files", [
    {"Spotify Account Data/Playlist1.json": b'{"playlists": [{"name": "x", "items": ["x", 3, null]}]}'},
    {"Takeout/YouTube and YouTube Music/playlists/x-videos.csv": b"Video ID,T\n" + b"a" * 200_000 + b",x\n"},
])
def test_odd_files_import_or_fail_with_a_message_not_a_500(client, files):
    r = client.post("/api/my/import", json={"files": {k: v.decode() for k, v in files.items()}}, headers=H)
    assert r.status_code == 400 and "error" in r.json()


def test_a_folder_upload_can_carry_apples_zipped_tracks_file(client):
    import base64
    import io
    import json as js
    import zipfile
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w") as z:
        z.writestr("Apple Music Library Tracks.json", js.dumps(
            [{"Track Identifier": 1, "Title": "Panama", "Artist": "Van Halen", "Favorite Status - Track": True}]))
    lists = js.dumps([{"Container Type": "Playlist", "Title": "Gym", "Playlist Item Identifiers": [1]}])
    r = client.post("/api/my/import", headers=H, json={
        "files": {"Apple Music Activity/Apple Music Library Playlists.json": lists},
        "zips": {"Apple Music Activity/Apple Music Library Tracks.json.zip": base64.b64encode(buf.getvalue()).decode()}})
    assert r.status_code == 201, r.text
    service.wait_imports()
    job = client.get("/api/my/import", headers=H).json()
    assert (job["service"], job["playlists"], job["songs"]["matched"], job["likes"]["matched"]) == ("apple", 1, 1, 1)


# ---- second review (Neon): an outage never turns into a miss ------------------------------------------------------
def test_rate_limits_beside_a_song_that_settles_never_become_misses(ytm, monkeypatch):
    """One song settles at once (YouTube Music's answer is still cached) while the others get 429s for a while: they wait
    and match, they are never settled as misses."""
    from ytmusicapi.exceptions import YTMusicServerError
    real, left = ytm.match, {"n": 30}

    def match(want):
        if left["n"]:
            left["n"] -= 1
            raise YTMusicServerError("Server returned HTTP 429: Too Many Requests.\n")
        return real(want)
    monkeypatch.setattr(ytm, "match", match)
    store = Store(account="owner")
    songs = [{"title": "Ready", "artists": ["X"], "video_id": "readyready1"}] + \
            [{"title": f"Song {i}", "artists": ["Y"]} for i in range(6)]
    store.xmatch_put("vid:readyready1", songs[0])
    iid = store.start_import("spotify", [("k", "Mix", songs)], [], [])
    waits = []
    assert bulk.run(iid, "owner", ytm, lambda a: Store(account=a), service.match_cached, sleep=waits.append) == "done"
    job = store.import_summary(iid)
    assert (job["songs"]["matched"], job["missed"]) == (7, [])
    assert waits, "a rate limit always pauses"


def test_an_html_error_page_is_an_outage_and_nothing_is_cached(ytm, monkeypatch):
    import json as js
    calls = {"n": 0}

    def song(video_id):
        calls["n"] += 1
        if calls["n"] <= 2:  # ytmusicapi parses YouTube's HTML 429 page as JSON before it looks at the status
            raise LookupError(f"YouTube Music has no track with id {video_id}") from js.JSONDecodeError("x", "<html>", 0)
        return Track(title="Real Song", artists=["Someone"], video_id=video_id)
    monkeypatch.setattr(ytm, "song", song)
    store = Store(account="owner")
    iid = store.start_import("youtube", [("k", "Mix", [{"title": "", "video_id": "realsong001"}])], [], [])
    waits = []
    assert bulk.run(iid, "owner", ytm, lambda a: Store(account=a), service.match_cached, sleep=waits.append) == "done"
    assert (store.import_summary(iid)["songs"]["matched"], len(waits)) == (1, 2)


def test_a_missing_video_or_channel_is_a_miss_but_never_cached(ytm):
    store = Store(account="owner")
    iid = store.start_import("youtube", [("k", "Mix", [{"title": "", "video_id": "ccccccccccc"}])], [],
                             [{"name": "A Vlogger", "artist_id": "UCvlogger000000000000001"}])
    assert bulk.run(iid, "owner", ytm, lambda a: Store(account=a), service.match_cached, sleep=lambda s: None) == "done"
    assert sorted(store.import_summary(iid)["missed"]) == ["A Vlogger", "ccccccccccc"]
    assert store.xmatch_get("vid:ccccccccccc") == (False, None), "the next import asks again"
    assert store.xmatch_get("channel:UCvlogger000000000000001") == (False, None)


def _zip_bytes(files: dict[str, bytes]) -> bytes:
    import io
    import zipfile
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w") as z:
        for k, v in files.items():
            z.writestr(k, v)
    return buf.getvalue()


def test_a_json_upload_is_decoded_off_the_event_loop(client, monkeypatch):
    import asyncio
    seen = []
    real = exports.Export.from_files

    def spy(*a, **k):
        try:
            asyncio.get_running_loop()
            seen.append("event loop")
        except RuntimeError:
            seen.append("worker thread")
        return real(*a, **k)
    monkeypatch.setattr(exports.Export, "from_files", spy)
    files = {k: v.decode() for k, v in spotify_files().items()}
    assert client.post("/api/my/import", json={"files": files}, headers=H).status_code == 201
    service.wait_imports()
    assert seen == ["worker thread"]


def test_top_level_files_and_zips_count_against_the_limits_and_nothing_stays_open(monkeypatch):
    monkeypatch.setattr(exports, "MAX_NESTED", 2)
    walks = []
    real = exports._Walk

    def track():
        w = real()
        walks.append(w)
        return w
    monkeypatch.setattr(exports, "_Walk", track)
    zips = {f"z{i}.zip": _zip_bytes({"a.json": b"{}"}) for i in range(3)}
    with pytest.raises(ValueError, match="too many zips"):
        exports.Export.from_files({}, zips)
    assert walks and not walks[-1].stack._exit_callbacks, "the zips opened before the refusal are closed"
    monkeypatch.setattr(exports, "MAX_FILE", 10)
    with pytest.raises(ValueError, match="too large"):
        exports.Export.from_files({"YourLibrary.json": b"x" * 11})


def test_a_utf16_text_playlist_travels_as_raw_bytes(client):
    import base64
    text = "Name\tArtist\tAlbum\nPanama\tVan Halen\t1984\n"
    raw = base64.b64encode(b"\xff\xfe" + text.encode("utf-16-le")).decode()
    r = client.post("/api/my/import", json={"raw": {"Road trip.txt": raw}}, headers=H)
    assert r.status_code == 201, r.text
    service.wait_imports()
    job = client.get("/api/my/import", headers=H).json()
    assert (job["service"], job["playlists"], job["songs"]["matched"]) == ("apple", 1, 1)


def test_unrelated_big_files_are_skipped_not_fatal(tmp_path, monkeypatch):
    monkeypatch.setattr(exports, "MAX_FILE", 4000)
    files = dict(takeout_files())
    files["Takeout/YouTube and YouTube Music/comments/comments.csv"] = b"Comment ID,Text\n" + b"c" * 30 + b",x\n" * 2000
    files["Takeout/Other/notes.xml"] = b"<?xml version='1.0'?><notes>" + b"n" * 9000 + b"</notes>"
    files["Takeout/Other/readme.txt"] = b"hello\n" * 2000
    (tmp_path / "t.zip").write_bytes(_zip_bytes(files))
    lib = exports.read(exports.Export.from_path(tmp_path / "t.zip"))
    assert lib.service == "youtube" and [p.name for p in lib.playlists] == ["Gym", "Old mix"]


def test_a_takeout_in_another_language_is_recognised_by_its_rows():
    base = "Takeout/YouTube et YouTube Music/"
    files = {
        base + "playlists/Sport-vidéos.csv": "ID de la vidéo,Horodatage de création\naaaaaaaaaaa,2024-04-24T09:05:28+00:00\n"
                                             "bbbbbbbbbbb,2024-04-24T09:06:28+00:00\n".encode(),
        base + "musique (bibliothèque et importations)/titres de la bibliothèque musicale.csv":
            "ID de la vidéo,Titre du titre,Titre de l'album,Nom de l'artiste 1\n"
            "aaaaaaaaaaa,Chanson,Album,Chanteuse\n".encode(),
        base + "abonnements/abonnements.csv":
            "ID de la chaîne,URL de la chaîne,Titre de la chaîne\nUCartist0000000000000001,http://x,L'Artiste\n".encode(),
    }
    lib = exports.read(exports.Export.from_files(files))
    assert lib.service == "youtube"
    assert [(p.name, [t.video_id for t in p.songs]) for p in lib.playlists] == [("Sport-vidéos", ["aaaaaaaaaaa", "bbbbbbbbbbb"])]
    assert [(t.title, t.artists, t.album) for t in lib.likes] == [("Chanson", ["Chanteuse"], "Album")]
    assert lib.artists == [{"name": "L'Artiste", "artist_id": "UCartist0000000000000001"}]


def test_the_videos_you_uploaded_are_not_songs_you_like():
    # Google's own columns: developers.google.com/data-portability/schema-reference/youtube
    me = "UC" + "m" * 22
    files = {
        "Takeout/y/video metadata/videos.csv":
            "Video ID,Approx Duration (ms),Video Audio Language,Video Category,Video Description (Original),Channel ID,"
            "Video Title (Original),Privacy,Video State,Video Create Timestamp\n"
            f"hhhhhhhhhh1,213000,en,People & Blogs,Our garden party,{me},Garden party,Private,Processed,2019-06-01T10:00:00+00:00\n",
        "Takeout/y/video metadata/video texts.csv":
            "Video ID,Create Time,Description Text Segments,Title Text Segments,Update Time\n"
            "hhhhhhhhhh1,2019-06-01T10:00:00+00:00,Our garden party,Garden party,2019-06-01T10:00:00+00:00\n",
        "Takeout/y/music (library and uploads)/music library songs.csv":
            "Video ID,Song Title,Album Title,Artist Name 1\naaaaaaaaaaa,1979,Mellon Collie,The Smashing Pumpkins\n",
    }
    lib = exports.read(exports.Export.from_files({k: v.encode() for k, v in files.items()}))
    assert ([(t.video_id, t.title) for t in lib.likes], lib.playlists) == ([("aaaaaaaaaaa", "1979")], [])


def test_a_playlist_file_name_made_to_be_slow_is_read_in_no_time():
    files = {f"Takeout/y/playlists/{'-' * 20_000}x.csv": b"Video ID,Playlist Video Creation Timestamp\naaaaaaaaaaa,2024\n",
             "Takeout/y/playlists/Road - trip--videos.csv": b"Video ID,Playlist Video Creation Timestamp\naaaaaaaaaaa,2024\n"}
    began = time.process_time()
    lib = exports.read(exports.Export.from_files(files))
    assert time.process_time() - began < 0.4
    assert "Road - trip" in [p.name for p in lib.playlists]


def test_video_ids_are_ascii_and_odd_values_are_coerced():
    files = {"Takeout/x/playlists/Mix-videos.csv": "Video ID,Playlist Video Creation Timestamp\n"
                                                   "ééééééééééé,2024\naaaaaaaaaaa,2024\n".encode(),
             "Spotify Account Data/Playlist1.json": b'{"playlists": [{"name": 7, "items": [{"track": '
                                                    b'{"trackName": 1999, "artistName": ["Prince"], "albumName": null}}]}]}'}
    assert [t.video_id for t in exports.read(exports.Export.from_files({k: v for k, v in files.items() if "Takeout" in k}))
            .playlists[0].songs] == ["aaaaaaaaaaa"]
    sp = exports.read(exports.Export.from_files({k: v for k, v in files.items() if "Spotify" in k}))
    assert [(p.name, [(t.title, t.artists) for t in p.songs]) for p in sp.playlists] == [("7", [("1999", ["Prince"])])]


def test_finished_import_workers_are_let_go(ytm):
    done = threading.Thread(target=lambda: None)
    done.start()
    done.join()
    service._imports.append(("owner", done))
    service.Deck("owner").import_library(exports.Export.from_files(spotify_files()))
    assert done not in [t for _, t in service._imports]
    service.wait_imports()


# ---- self-check: unbounded growth, cancelled work ---------------------------------------------------------------
def test_only_the_latest_import_keeps_its_work_list(deck_env, tmp_path):
    s = Store(tmp_path / "t.db")
    for _ in range(3):
        iid = s.start_import("spotify", [], [{"title": "x", "artists": ["y"]}], [])
        s.settle_items(iid, [(s.pending_items(iid, 1)[0], None)])
        s.finish_import(iid)
    assert s.db.execute("SELECT COUNT(DISTINCT import_id) FROM import_items").fetchone()[0] == 1
    assert s.import_summary()["likes"]["total"] == 1, "the latest summary is intact"


def test_a_playlist_deleted_during_its_import_gets_no_more_songs(deck_env, tmp_path):
    s = Store(tmp_path / "t.db")
    iid = s.start_import("spotify", [("k", "Mix", [{"title": "a", "artists": ["x"]}, {"title": "b", "artists": ["x"]}])], [], [])
    first, second = s.pending_items(iid, 2)
    s.settle_items(iid, [(first, {"video_id": "aaaaaaaaaaa", "title": "a"})])
    assert s.delete_playlist(first["target"])
    s.settle_items(iid, [(second, {"video_id": "bbbbbbbbbbb", "title": "b"})])
    assert s.db.execute("SELECT COUNT(*) FROM playlist_items").fetchone()[0] == 0, "no orphan rows"


# ---- pre-push review: a systematic break blames no song; one bad song doesn't slow everything -------------------
def test_when_every_lookup_breaks_no_song_becomes_a_miss(ytm, monkeypatch):
    def match(want):
        raise KeyError("contents")  # ytmusicapi can't parse anything YouTube sends
    monkeypatch.setattr(ytm, "match", match)
    monkeypatch.setattr(bulk, "GIVE_UP_AFTER", 3)
    store = Store(account="owner")
    iid = store.start_import("spotify", [("k", "Mix", [{"title": f"S{i}", "artists": ["X"]} for i in range(30)])], [], [])
    waits = []
    assert bulk.run(iid, "owner", ytm, lambda a: Store(account=a), service.match_cached, sleep=waits.append) == "failed"
    job = store.import_summary(iid)
    assert (job["missed_count"], job["done"]) == (0, 0), "nothing blamed on the songs"
    assert "couldn't read" in job["error"] and waits


def test_cached_answers_are_no_proof_that_lookups_work(ytm, monkeypatch):
    """A re-import: half the songs answer from the match cache while every real lookup breaks. The breaking half
    must not be settled as misses."""
    def match(want):
        raise KeyError("contents")
    monkeypatch.setattr(ytm, "match", match)
    monkeypatch.setattr(bulk, "GIVE_UP_AFTER", 3)
    store = Store(account="owner")
    songs = [{"title": f"S{i}", "artists": ["X"]} for i in range(12)]
    for t in songs[:6]:
        store.xmatch_put(service.match_key(t), {"video_id": f"cached{t['title']:0>5}"[:11], "title": t["title"]})
    iid = store.start_import("spotify", [("k", "Mix", songs)], [], [])
    bulk.run(iid, "owner", ytm, lambda a: Store(account=a), service.match_cached, sleep=lambda s: None,
             cached=lambda st, t: st.xmatch_get(service.match_key(t))[0])
    assert store.import_summary(iid)["missed_count"] == 0


def test_one_song_stuck_on_an_outage_does_not_slow_the_rest(ytm, monkeypatch):
    real = ytm.match

    def match(want):
        if want.title == "Unlucky":
            raise requests.ConnectionError("this one host is down")
        return real(want)
    monkeypatch.setattr(ytm, "match", match)
    monkeypatch.setattr(bulk, "GIVE_UP_AFTER", 3)
    store = Store(account="owner")
    songs = [{"title": "Unlucky", "artists": ["X"]}] + [{"title": f"Song {i}", "artists": ["Y"]} for i in range(59)]
    iid = store.start_import("spotify", [("k", "Mix", songs)], [], [])
    waits = []
    assert bulk.run(iid, "owner", ytm, lambda a: Store(account=a), service.match_cached, sleep=waits.append) == "done"
    job = store.import_summary(iid)
    assert job["songs"]["matched"] == 59
    assert job["missed"] == ["Unlucky — X (not checked: YouTube Music kept failing; import again to retry)"], \
        "set aside for a retry, not called missing, and the import still finishes"
    assert store.xmatch_get(service.match_key({"title": "Unlucky", "artists": ["X"]})) == (False, None), "never cached"
    assert len(waits) <= 3 and max(waits, default=0) <= 60, f"batches that made progress didn't pause: {waits}"


def test_one_odd_row_or_an_id_like_header_does_not_hide_a_takeout_file():
    files = {
        "t/bibliotheque.csv": b"Identifiant,Titre,Album,Artiste 1\n"  # an 11-letter header word, like a video id
                              b"aaaaaaaaaaa,Chanson,Album,Chanteuse\nbbbbbbbbbbb,Sans artiste,Album\n"
                              b"ccccccccccc,Autre,Album,Quelqu'un\n",
    }
    lib = exports.read(exports.Export.from_files(files))
    assert [t.title for t in lib.likes] == ["Chanson", "Sans artiste", "Autre"]


def test_a_text_export_with_old_mac_line_endings_reads(tmp_path):
    rows = "\r".join(["Name\tArtist\tAlbum"] + [f"Song {i}\tSinger\tAlbum" for i in range(400)]) + "\r"
    lib = exports.read(exports.Export.from_files({"Long.txt": b"\xff\xfe" + rows.encode("utf-16-le")}))
    assert len(lib.playlists[0].songs) == 400


def test_looking_through_heads_has_a_budget(monkeypatch):
    monkeypatch.setattr(exports, "PEEK_TOTAL", 5000)
    files = {f"x/f{i}.csv": b"a,b\n" + b"1,2\n" * 500 for i in range(10)}
    with pytest.raises(ValueError, match="too many files to look through"):
        exports.read(exports.Export.from_files(files))


def test_a_playlist_link_import_lets_finished_workers_go_too(ytm, monkeypatch):
    done = threading.Thread(target=lambda: None)
    done.start()
    done.join()
    service._imports.append(("owner", done))
    monkeypatch.setattr(ytm, "playlist_tracks", lambda pid, limit=100: (
        {"title": "Gym"}, [Track(title="Lift", artists=["X"], video_id="lllllllllll")]), raising=False)
    service.Deck("owner").import_playlist("https://music.youtube.com/playlist?list=PLgym")
    assert done not in [t for _, t in service._imports]
    service.wait_imports()


def test_the_youtube_music_cache_survives_many_threads_past_its_size_limit():
    """A library import runs 6 lookups at once; past 500 entries one thread trims the cache while others add to it.
    The cache below hands over the CPU between entries while it is walked, so an unlocked write lands mid-walk."""
    import time as _time

    from tapedeck.ytm import YTM

    class SlowWalk(dict):
        def items(self):
            for k in list(super().keys()) + [None]:
                _time.sleep(0.0005)  # another thread runs here
                if k is None:
                    break
                if len(self) != walk_len[0]:
                    raise RuntimeError("dictionary changed size during iteration")
                yield k, self[k]

    walk_len = [0]

    class Watched(SlowWalk):
        def items(self):
            walk_len[0] = len(self)
            return super().items()

    y = YTM.__new__(YTM)  # no network client needed: only the cache is used
    y.gap, y._lock, y._last, y._cache = 0.0, threading.Lock(), 0.0, Watched()
    y._cache_lock = threading.Lock()
    for i in range(500):
        y._cache[("old", i)] = (float(i), i)
    errors = []

    def work(n):
        try:
            for i in range(40):
                y._cached(("k", n, i), 60, lambda i=i: i)
        except RuntimeError as e:
            errors.append(e)
    threads = [threading.Thread(target=work, args=(n,)) for n in range(6)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    assert errors == [], errors[:1]


def test_a_restart_fails_link_imports_but_leaves_resumable_library_imports_importing(deck_env, tmp_path):
    """main fails every playlist left "importing" at start; a library import's playlists resume instead."""
    s = Store(tmp_path / "t.db")
    link = s.create_playlist("From a link", source="spotify", source_url="https://x", state="importing")
    iid = s.start_import("spotify", [("k", "From an export", [{"title": "a", "artists": ["x"]}])], [], [])
    lib_pid = s.pending_items(iid, 1)[0]["target"]
    assert s.fail_importing_playlists() == 1
    assert (s.playlist_meta(link)["state"], s.playlist_meta(lib_pid)["state"]) == ("failed", "importing")


# ---- pre-merge review -------------------------------------------------------------------------------------------
def test_imported_likes_are_taste_not_listening_history(deck_env, tmp_path):
    s = Store(tmp_path / "t.db")
    s.add_event({"video_id": "playedsong1", "title": "Played"}, "play")
    iid = s.start_import("spotify", [], [{"title": f"L{i}", "artists": ["X"]} for i in range(5)], [])
    s.settle_items(iid, [(it, {"video_id": f"liked{n:06d}", "title": f"L{n}"}) for n, it in enumerate(s.pending_items(iid, 5))])
    assert [h["event"] for h in s.history(100)] == ["play"], "History shows what you played"
    assert len(s.liked()) == 5, "the likes still count"


def test_an_imported_like_keeps_the_length_of_its_match(deck_env, tmp_path):
    """The iPhone ends a song at the server's length: YouTube's stream claims twice the real one."""
    s = Store(tmp_path / "t.db")
    iid = s.start_import("spotify", [], [{"title": "L", "artists": ["X"]}], [])
    s.settle_items(iid, [(s.pending_items(iid, 1)[0], {"video_id": "liked000000", "title": "L", "duration": 215})])
    assert [t["duration"] for t in s.liked_tracks()] == [215]


def test_imported_likes_keep_one_order_whatever_batches_they_came_in(ytm, monkeypatch):
    real, slow = ytm.match, {"Song 2", "Song 5"}

    def match(want):
        if want.title in slow:
            slow.discard(want.title)
            raise requests.ReadTimeout("YouTube Music took too long")
        return real(want)
    monkeypatch.setattr(ytm, "match", match)
    store, titles = Store(account="owner"), [f"Song {i}" for i in range(30)]
    iid = store.start_import("spotify", [], [{"title": t, "artists": ["X"]} for t in titles], [])
    assert bulk.run(iid, "owner", ytm, lambda a: Store(account=a), service.match_cached, sleep=lambda s: None) == "done"
    assert [t["title"] for t in store.liked_tracks()] == titles[::-1], "the last one liked comes first"


def test_a_zip_declaring_too_many_entries_is_refused_before_its_directory_is_read(tmp_path, monkeypatch):
    import zipfile
    monkeypatch.setattr(exports, "MAX_ENTRIES", 50)
    with zipfile.ZipFile(tmp_path / "many.zip", "w") as z:
        for i in range(60):
            z.writestr(f"e{i}", b"")
    real = zipfile.ZipFile.__init__
    opened = []
    monkeypatch.setattr(zipfile.ZipFile, "__init__", lambda self, *a, **k: opened.append(1) or real(self, *a, **k))
    with pytest.raises(ValueError, match="too many files"):
        exports.Export.from_path(tmp_path / "many.zip")
    assert opened == [], "refused from the end record, before ZipFile read the central directory"


@pytest.mark.parametrize("bad", ["cut", "method"])
def test_a_damaged_or_unreadable_zip_entry_is_a_400_message(client, tmp_path, bad):
    import zipfile
    with zipfile.ZipFile(tmp_path / "x.zip", "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("Spotify Account Data/YourLibrary.json", b'{"tracks": []}' + b" " * 5000)
    raw = bytearray((tmp_path / "x.zip").read_bytes())
    if bad == "cut":  # a download cut off mid-entry: the deflate stream is garbage
        i = raw.index(b"YourLibrary.json") + len(b"YourLibrary.json")
        raw[i + 5:i + 25] = b"\xff" * 20
    else:  # a compression method Python can't read (93 = zstd in newer zips)
        raw[8:10] = (93).to_bytes(2, "little")
        c = raw.index(b"PK\x01\x02")
        raw[c + 10:c + 12] = (93).to_bytes(2, "little")
    r = client.post("/api/my/import", content=bytes(raw), headers=ZIP)
    assert r.status_code == 400, r.text


def test_line_separator_characters_in_names_dont_break_json():
    data = '{"playlists": [{"name": "Road Trip", "items": [{"track": {"trackName": "A B", "artistName": "C\u0085D"}}]}]}'
    lib = exports.read(exports.Export.from_files({"Spotify Account Data/Playlist1.json": data.encode()}))
    assert [(p.name, [t.title for t in p.songs]) for p in lib.playlists] == [("Road Trip", ["A B"])]
